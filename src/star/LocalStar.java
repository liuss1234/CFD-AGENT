package macro;

import java.nio.file.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import star.common.*;
import star.base.report.*;
import star.flow.MassFlowReport;
import star.flow.MomentReport;

/** One macro for both phases. The host substitutes only a bounded integer.
 *  Zero means reopen only. Probe reports are created AFTER saving, never persisted. */
public class LocalStar extends StarMacro {
    private static final int STEPS = 0;

    private static double finite(double n) {
        if (!Double.isFinite(n)) throw new IllegalStateException("INVALID_FIELD");
        return n;
    }
    private static String label(String value) {
        return value.replaceAll("[\\p{Cntrl}]", " ");
    }
    private static double average(Simulation s, FieldFunction field, Collection<Region> regions) {
        VolumeAverageReport report = s.getReportManager().createReport(VolumeAverageReport.class);
        report.setFieldFunction(field);
        report.getParts().setObjects(regions);
        return finite(report.getReportMonitorValue());
    }
    public void execute() {
        Simulation s = getActiveSimulation();
        List<Region> regions = new ArrayList<>(s.getRegionManager().getRegions());
        if (regions.isEmpty()) throw new IllegalStateException("NO_REGIONS");
        for (Region region : regions) {
            PhysicsContinuum pc = region.getPhysicsContinuum();
            if (pc == null || pc.getModelManager().hasModel(SteadyModel.class) == null)
                throw new IllegalStateException("NEED_STEADY_CONTINUUM");
        }
        FieldFunction pressure = s.getFieldFunctionManager().getFunction("Pressure");
        FieldFunction velocity = s.getFieldFunctionManager().getFunction("Velocity");
        if (pressure == null || velocity == null) throw new IllegalStateException("NEED_FLOW_FIELDS");
        SimulationIterator it = s.getSimulationIterator();
        int start = it.getCurrentIteration();
        if (STEPS > 0) {
            if (Files.exists(Paths.get(resolvePath("terminal.sim")))) throw new IllegalStateException("OUTPUT_EXISTS");
            it.step(STEPS);
            if (it.getCurrentIteration() - start != STEPS) throw new IllegalStateException("STEP_MISMATCH");
        }
        // STAR 2510 can return false on a loaded solution even after field access.
        // Never initialize on reopen; compare stored iteration and independent field probes instead.
        if (STEPS > 0 && !s.getSolution().isInitialized()) throw new IllegalStateException("NO_SOLUTION");
        if (STEPS > 0) s.saveState(resolvePath("terminal.sim"));
        List<String> values = new ArrayList<>();
        for (Report report : s.getReportManager().getObjects()) {
            if (report instanceof MassFlowReport || report instanceof AreaAverageReport || report instanceof MomentReport) {
                values.add("report\t" + report.getClass().getSimpleName() + "\t" + label(report.getPresentationName())
                    + "\t" + label(report.getUnits().getPresentationName()) + "\t" + finite(report.getReportMonitorValue()));
            }
        }
        Collections.sort(values);
        for (ResidualMonitor monitor : s.getMonitorManager().getResidualMonitors()) {
            MonitorData history = monitor.getAllSamples();
            double[] x = history.getXValues(), y = history.getYValues();
            if (y.length > 0 && x.length == y.length && x[x.length-1] == it.getCurrentIteration())
                values.add("residual\t" + label(monitor.getPresentationName()) + "\t" + finite(y[y.length-1]));
        }
        ElementCountReport count = s.getReportManager().createReport(ElementCountReport.class);
        count.getParts().setObjects(regions);
        values.add(0, "field\t" + start + "\t" + it.getCurrentIteration() + "\t" + regions.size()
            + "\t" + (long) finite(count.getReportMonitorValue()) + "\t" + average(s,pressure,regions)
            + "\t" + average(s,velocity.getMagnitudeFunction(),regions));
        values.add("complete");
        try {
            Files.write(Paths.get(resolvePath(STEPS == 0 ? "readback.tsv" : "solve.tsv")), values,
                        StandardCharsets.UTF_8, StandardOpenOption.CREATE_NEW);
        } catch (java.io.IOException e) { throw new IllegalStateException(e); }
        s.println("LOCAL_STAR_COMPLETE");
    }
}
