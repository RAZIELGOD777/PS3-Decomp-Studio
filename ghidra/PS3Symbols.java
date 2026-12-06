// Pre-analysis for the PS3 Decomp Studio, from symbols.tsv:
//   sets r2 to each function's TOC, so globals reached through r2 resolve to real addresses;
//   creates every function the descriptor table (.opd) lists, and types the descriptors;
//   names the PRX library call stubs, their slots, exports and kernel calls.
//@category PS3
import ghidra.app.cmd.disassemble.DisassembleCommand;
import ghidra.app.cmd.function.CreateFunctionCmd;
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.*;
import ghidra.program.model.data.*;
import ghidra.program.model.lang.Register;
import ghidra.program.model.listing.*;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.symbol.SourceType;
import java.math.BigInteger;
import java.nio.file.*;
import java.util.*;

public class PS3Symbols extends GhidraScript {
    @Override public void run() throws Exception {
        String[] args = getScriptArgs();
        String path = args.length > 0 ? args[0] : "symbols.tsv";
        String mode = args.length > 1 ? args[1] : "normal";
        boolean direct = args.length < 3 || !args[2].equals("0");
        // Options > Analysis mode: fast skips the slowest analyzers, thorough hunts for more functions
        String[] off = mode.equals("fast") ? new String[] { "Decompiler Switch Analysis", "Stack", "Function ID", "Non-Returning Functions - Discovered", "Call Convention ID", "Embedded Media" }
                     : new String[] { "Embedded Media" };
        for (String a : off) try { setAnalysisOption(currentProgram, a, "false"); } catch (Exception e) { }
        if (mode.equals("thorough")) try { setAnalysisOption(currentProgram, "Aggressive Instruction Finder", "true"); } catch (Exception e) { }
        println("PS3Symbols: analysis mode " + mode);

        // .toc and .opd hold addresses fixed at link time: read-only lets Ghidra fold every r2-relative load
        // into the real global (DAT_..., strings) instead of printing "TOC + -0x7ff4"
        for (MemoryBlock b : currentProgram.getMemory().getBlocks())
            if (b.getName().startsWith(".toc") || b.getName().startsWith(".opd")) b.setWrite(false);
        List<String[]> rows = new ArrayList<>();
        for (String line : Files.readAllLines(Paths.get(path))) {
            String[] c = line.split("\t", -1);
            if (c.length >= 3) rows.add(c);
        }
        AddressSet starts = new AddressSet();
        int opds = 0, slots = 0, labels = 0, notes = 0, ranges = 0, failed = 0;
        DataType ptr = new Pointer32DataType();
        for (String[] c : rows) {
            Address a = toAddr(Long.decode(c[0]));
            if (currentProgram.getMemory().getBlock(a) == null) {
                if (failed++ < 5) println("PS3Symbols: no memory at " + a + " for " + c[1]);
                continue;
            }
            try {
                switch (c[2]) {
                    case "toc": {
                        // r2 holds the TOC in all PS3 code: tell Ghidra, so r2-relative loads become addresses
                        Register r2 = currentProgram.getRegister("r2");
                        for (MemoryBlock b : currentProgram.getMemory().getBlocks())
                            if (b.isExecute()) currentProgram.getProgramContext().setValue(r2, b.getStart(), b.getEnd(), BigInteger.valueOf(a.getOffset()));
                        createLabel(a, "TOC", true, SourceType.IMPORTED);
                        println("PS3Symbols: r2 = TOC = " + a);
                        break;
                    }
                    case "r2": {
                        // code whose functions use another TOC (big games have several)
                        Register r2 = currentProgram.getRegister("r2");
                        currentProgram.getProgramContext().setValue(r2, a, toAddr(Long.decode(c[1])), new BigInteger(c[3].substring(2), 16));
                        ranges++;
                        break;
                    }
                    case "entry": case "func":
                        starts.add(a);
                        break;
                    case "opd": {
                        // a function descriptor { code address, toc }: a callback in C then reads &PTR_FUN_...
                        clearListing(a, a.add(7));
                        createData(a, ptr);
                        createDWord(a.add(4));
                        opds++;
                        break;
                    }
                    case "slot": {
                        createLabel(a, c[1], true, SourceType.IMPORTED);
                        clearListing(a, a.add(3));
                        Data d = createData(a, ptr);
                        if (direct) MutabilitySettingsDefinition.DEF.setChoice(d, MutabilitySettingsDefinition.CONSTANT);
                        slots++;
                        break;
                    }
                    case "sys":
                        setPreComment(a, "LV2 kernel call: " + c[1]);
                        notes++;
                        break;
                    default:
                        createLabel(a, c[1], true, SourceType.IMPORTED);
                        labels++;
                }
            } catch (Exception e) {
                if (failed++ < 5) println("PS3Symbols: skipped " + c[1] + " at " + a + ": " + e.getMessage());
            }
        }
        // all functions at once: much faster than one at a time
        println("PS3Symbols: creating " + starts.getNumAddresses() + " functions from the descriptor table");
        new DisassembleCommand(starts, null, true).applyTo(currentProgram, monitor);
        new CreateFunctionCmd(starts, SourceType.DEFAULT).applyTo(currentProgram, monitor);
        // Ghidra's PPC64 loader names functions from .opd ".opd.FUN_..."; give them back their plain names
        int plain = 0;
        for (Function f : currentProgram.getFunctionManager().getFunctions(true))
            if (f.getName().startsWith(".opd.")) try { f.setName(null, SourceType.DEFAULT); plain++; } catch (Exception e) { }
        int named = 0;
        for (String[] c : rows) {
            if (!c[2].equals("func")) continue;
            Address a = toAddr(Long.decode(c[0]));
            try {
                Function f = getFunctionAt(a);
                if (f == null) f = createFunction(a, c[1]);
                if (f == null) { if (failed++ < 5) println("PS3Symbols: no function at " + a + " for " + c[1]); continue; }
                f.setName(c[1], SourceType.IMPORTED);
                if (c.length > 3 && !c[3].isEmpty()) f.setComment("PS3 library function from " + c[3]);
                named++;
            } catch (Exception e) {
                if (failed++ < 5) println("PS3Symbols: skipped " + c[1] + " at " + a + ": " + e.getMessage());
            }
        }
        println("PS3Symbols: " + currentProgram.getFunctionManager().getFunctionCount() + " functions (" + named + " named), " + opds + " descriptors, " + slots + " import slots, "
            + labels + " labels, " + notes + " kernel calls, " + ranges + " stretches with another TOC" + (failed > 0 ? ", " + failed + " skipped" : ""));
    }
}
