// Post-analysis: decompiles every function on all CPU cores.
//   out/src/NNN.c       C for 1000 functions each
//   out/functions.tsv   address, name, size, file, byte offset, byte length, signature
//   out/calls.tsv       address, then the addresses it calls
//   out/game.h          every signature
//   out/syscalls.tsv    function address, LV2 kernel call it makes
//   out/done            written last
//@category PS3
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.*;
import ghidra.app.decompiler.parallel.*;
import ghidra.program.model.address.Address;
import ghidra.program.model.listing.*;
import ghidra.util.task.TaskMonitor;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;

public class PS3DecompileAll extends GhidraScript {
    static String clean(String s) { return s == null ? "" : s.replace('\t', ' ').replace('\n', ' ').replace('\r', ' '); }

    @Override public void run() throws Exception {
        String outDir = getScriptArgs().length > 0 ? getScriptArgs()[0] : "decomp";
        Path out = Paths.get(outDir), src = out.resolve("src");
        Files.createDirectories(src);
        Set<Address> imports = new HashSet<>();
        Path imp = out.getParent() == null ? null : out.getParent().resolve("imports.tsv");
        if (imp != null && Files.exists(imp))
            for (String l : Files.readAllLines(imp)) { String[] c = l.split("\t"); if (c.length > 1) imports.add(toAddr(Long.decode(c[0]))); }

        // kernel calls (sc) inside each function, for the System calls tab
        Path syms = out.getParent() == null ? null : out.getParent().resolve("symbols.tsv");
        if (syms != null && Files.exists(syms)) {
            PrintWriter sc = new PrintWriter(Files.newBufferedWriter(out.resolve("syscalls.tsv")));
            for (String l : Files.readAllLines(syms)) {
                String[] c = l.split("\t", -1);
                if (c.length < 3 || !c[2].equals("sys")) continue;
                Function f = getFunctionContaining(toAddr(Long.decode(c[0])));
                if (f != null) sc.println(f.getEntryPoint() + "\t" + c[1]);
            }
            sc.close();
        }
        for (Function f : currentProgram.getFunctionManager().getFunctions(true))
            if (f.getName().startsWith(".opd.")) try { f.setName(null, ghidra.program.model.symbol.SourceType.DEFAULT); } catch (Exception e) { }
        List<Function> all = new ArrayList<>(), work = new ArrayList<>();
        for (Function f : currentProgram.getFunctionManager().getFunctions(true)) {
            all.add(f);
            if (!imports.contains(f.getEntryPoint()) && !f.isExternal() && !f.isThunk()) work.add(f);
        }
        println("PS3Stage: analysis finished, decompiling " + work.size() + " functions on " + Runtime.getRuntime().availableProcessors() + " cores");
        Map<Address, String[]> res = new ConcurrentHashMap<>();
        AtomicInteger done = new AtomicInteger(), failed = new AtomicInteger();
        int total = work.size();
        DecompilerCallback<Void> cb = new DecompilerCallback<>(currentProgram, di -> {
            DecompileOptions o = new DecompileOptions();
            o.grabFromProgram(currentProgram);
            o.setPRECommentIncluded(true); // shows the "LV2 kernel call" notes
            di.setOptions(o);
            di.toggleCCode(true);
            di.toggleSyntaxTree(false);
            di.setSimplificationStyle("decompile");
        }) {
            @Override public Void process(DecompileResults r, TaskMonitor m) {
                Function f = r.getFunction();
                String body, sig = "";
                if (r.decompileCompleted() && r.getDecompiledFunction() != null) {
                    body = r.getDecompiledFunction().getC();
                    sig = r.getDecompiledFunction().getSignature();
                } else {
                    failed.incrementAndGet();
                    body = "// Ghidra could not decompile this function: " + r.getErrorMessage() + "\n";
                }
                res.put(f.getEntryPoint(), new String[] { body, sig });
                int n = done.incrementAndGet();
                if (n % 500 == 0 || n == total) println("PS3DecompileAll: " + n + "/" + total);
                return null;
            }
        };
        int timeout = 90;
        if (getScriptArgs().length > 1) try { timeout = Integer.parseInt(getScriptArgs()[1]); } catch (Exception e) { }
        cb.setTimeout(timeout);
        try { ParallelDecompiler.decompileFunctions(cb, work, monitor); } finally { cb.dispose(); }

        PrintWriter idx = new PrintWriter(Files.newBufferedWriter(out.resolve("functions.tsv")));
        PrintWriter calls = new PrintWriter(Files.newBufferedWriter(out.resolve("calls.tsv")));
        PrintWriter hdr = new PrintWriter(Files.newBufferedWriter(out.resolve("game.h")));
        hdr.println("// " + currentProgram.getName() + ": every function signature, decompiled with Ghidra.");
        hdr.println("// Not original source: names are Ghidra's (FUN_<address>) except PS3 library and kernel functions.\n#pragma once\n");
        int per = 1000, k = 0;
        OutputStream cur = null; String curName = null; long off = 0;
        for (Function f : all) {
            Address a = f.getEntryPoint();
            StringBuilder cl = new StringBuilder(a.toString());
            for (Function t : f.getCalledFunctions(monitor)) {
                Function tt = t.isThunk() ? t.getThunkedFunction(true) : t;
                if (tt != null) cl.append('\t').append(tt.getEntryPoint());
            }
            calls.println(cl);
            String[] r = res.get(a);
            if (r == null) { // import stub or skipped: index only
                idx.println(a + "\t" + clean(f.getName()) + "\t" + f.getBody().getNumAddresses() + "\t\t0\t0\t" + clean(f.getPrototypeString(false, false)));
                continue;
            }
            if (k % per == 0) {
                if (cur != null) cur.close();
                curName = String.format("src/%03d.c", k / per);
                cur = new BufferedOutputStream(Files.newOutputStream(out.resolve(curName)));
                byte[] head = ("// Decompiled with Ghidra from " + currentProgram.getName() + " by the PS3 Decomp Studio.\n// Not original source code.\n#include \"../game.h\"\n\n").getBytes(StandardCharsets.UTF_8);
                cur.write(head); off = head.length;
            }
            k++;
            byte[] b = ("// " + f.getName() + " @ 0x" + a + "  (" + f.getBody().getNumAddresses() + " bytes)\n" + r[0] + "\n").getBytes(StandardCharsets.UTF_8);
            cur.write(b);
            idx.println(a + "\t" + clean(f.getName()) + "\t" + f.getBody().getNumAddresses() + "\t" + curName + "\t" + off + "\t" + b.length + "\t" + clean(r[1]));
            off += b.length;
            if (!r[1].isEmpty()) hdr.println(r[1]);
        }
        if (cur != null) cur.close();
        idx.close(); calls.close(); hdr.close();
        Files.writeString(out.resolve("done"), done.get() + " functions, " + failed.get() + " failed\n");
        println("PS3DecompileAll: finished, " + done.get() + " functions, " + failed.get() + " failed");
    }
}
