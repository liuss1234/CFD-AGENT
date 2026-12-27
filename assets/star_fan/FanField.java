package macro;

import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import star.common.*;
import star.base.report.*;
import star.flow.*;
import star.motion.*;
import star.material.*;
import star.keturb.*;

/** The same evidence routine runs on the live field and in a fresh, read-only process. */
public class FanField extends StarMacro {
    private static final int LIMIT = 0;
    private final List<String> rows = new ArrayList<>();
    private static double finite(double x) {
        if (!Double.isFinite(x)) throw new IllegalStateException("NONFINITE");
        return x;
    }
    private void put(String name, double v) {
        rows.add(name+"\t"+finite(v));
    }
    private void history(String name, PlotableMonitor m) {
        MonitorData data = m.getAllSamples();
        double[] x = data.getXValues(), y = data.getYValues();
        for (int i=0; i<x.length; ++i) rows.add(name+"\t"+finite(x[i])+"\t"+finite(y[i]));
    }
    private double profile(ScalarProfile profile) {
        return profile.getMethod(ConstantScalarProfileMethod.class).getQuantity().getSIValue();
    }
    private void sample(Simulation s) {
        put("Iteration",s.getSimulationIterator().getCurrentIteration());
        Region rotor = s.getRegionManager().getRegion("Rotation");
        RotatingReferenceFrame frame = (RotatingReferenceFrame)rotor.getValues().get(MotionSpecification.class).getReferenceFrame();
        put("Omega",frame.getRotationRate().getSIValue());
        for (int i=0; i<3; i++) {
            put("Axis"+i,frame.getAxisDirection().getVector().get(i));
            put("Origin"+i,frame.getAxisOrigin().getVector().get(i));
        }
        for (String name : new String[]{"BladeLE_2","BladePS_2","BladeSS_2","BladeTip","Hub","CasingShroud_3"}) {
            Boundary b = rotor.getBoundaryManager().getBoundary(name);
            if (!(b.getBoundaryType() instanceof WallBoundary)) throw new IllegalStateException("WALL");
            put("Lab."+name,b.getConditions().get(WallReferenceFrameOption.class).getSelectedElement()==ReferenceFrameOption.Type.LAB_FRAME?1:0);
        }
        PhysicsContinuum pc = rotor.getPhysicsContinuum();
        if (pc.getModelManager().hasModel(SteadyModel.class)==null || pc.getModelManager().hasModel(RkeTwoLayerTurbModel.class)==null)
            throw new IllegalStateException("PHYSICS");
        Material air = pc.getModelManager().getModel(SingleComponentGasModel.class).getMaterial();
        put("Density",air.getMaterialProperties().getMaterialProperty(ConstantDensityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).getQuantity().getSIValue());
        put("Viscosity",air.getMaterialProperties().getMaterialProperty(DynamicViscosityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).getQuantity().getSIValue());
        Boundary in = s.getRegionManager().getRegion("In").getBoundaryManager().getBoundary("Inlet");
        Boundary out = s.getRegionManager().getRegion("Out").getBoundaryManager().getBoundary("Outlet");
        put("SetTotal",profile(in.getValues().get(TotalPressureProfile.class)));
        put("SetMass",profile(out.getValues().get(MassFlowRateProfile.class)));
        put("Interfaces",s.getInterfaceManager().getObjects().size());
        for (Monitor m : s.getMonitorManager().getMonitors()) {
            if (m instanceof ResidualMonitor) {
                ResidualMonitor r = (ResidualMonitor)m;
                history(r.getPresentationName(),r);
                put("Scale."+r.getPresentationName(),r.getNormalizationType().getNormalizationFactor());
            } else if (m instanceof ReportMonitor) {
                ReportMonitor r = (ReportMonitor)m;
                Report report = r.getReport();
                history(report.getPresentationName(),r);
                put(report.getPresentationName(),report.getReportMonitorValue());
            }
        }
        ElementCountReport count = s.getReportManager().createReport(ElementCountReport.class);
        for (Region r : s.getRegionManager().getRegions()) {
            count.getParts().setObjects(r);
            put("Cells."+r.getPresentationName(),count.getReportMonitorValue());
        }
        for (String n : new String[]{"Pressure","Velocity","TurbulentKineticEnergy","TurbulentDissipationRate"}) {
            FieldFunction f = Objects.requireNonNull(s.getFieldFunctionManager().getFunction(n),n);
            if (n.equals("Velocity")) f = f.getMagnitudeFunction();
            MinReport min = s.getReportManager().createReport(MinReport.class);
            MaxReport max = s.getReportManager().createReport(MaxReport.class);
            min.getParts().setObjects(s.getRegionManager().getRegions());
            max.getParts().setObjects(s.getRegionManager().getRegions());
            min.setFieldFunction(f);
            max.setFieldFunction(f);
            put("Min."+n,min.getReportMonitorValue());
            put("Max."+n,max.getReportMonitorValue());
        }
    }
    public void execute() {
        Simulation s = getActiveSimulation();
        SimulationIterator it = s.getSimulationIterator();
        if (LIMIT>0) {
            if (it.getCurrentIteration()!=0 || Files.exists(Paths.get(resolvePath("terminal.sim")))) throw new IllegalStateException("FRESH_JOB_REQUIRED");
            int goal = 200;
            while (true) {
                it.step(goal-it.getCurrentIteration());
                if (it.getCurrentIteration()!=goal || !s.getSolution().isInitialized()) throw new IllegalStateException("EARLY_EXIT");
                double peak = 0;
                int equations = 0;
                for (ResidualMonitor m : s.getMonitorManager().getResidualMonitors()) {
                    double[] y = m.getAllSamples().getYValues();
                    peak = Math.max(peak,finite(y[y.length-1]));
                    equations++;
                }
                if (equations!=6) throw new IllegalStateException("EQUATIONS");
                s.println("L04 residual gate " + goal + " " + peak);
                if (peak<=1e-4 || goal>=LIMIT) break;
                if (goal==200) s.saveState(resolvePath("step200.sim"));
                goal = Math.min(goal+40,LIMIT);
                s.println("L04 residual above target, extending to " + goal);
            }
            s.saveState(resolvePath("terminal.sim"));
        }
        sample(s);
        try {
            Files.write(Paths.get(resolvePath("evidence.tsv")),rows,StandardCharsets.UTF_8,StandardOpenOption.CREATE_NEW);
        } catch (java.io.IOException e) { throw new IllegalStateException(e); }
        s.println("L04 field complete");
    }
}
