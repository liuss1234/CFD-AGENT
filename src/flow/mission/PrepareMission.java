package macro;

import java.io.File;
import star.common.*;
import star.base.report.*;
import star.flow.*;
import star.material.*;
import star.metrics.ThreeDimensionalModel;
import star.segregatedflow.SegregatedFlowModel;

/** Built-in single-region air setup. The second process reopens and measures the saved state. */
public class PrepareMission extends StarMacro {
    private void reports(Simulation s, Boundary b, String suffix) {
        AreaAverageReport pressure = s.getReportManager().createReport(AreaAverageReport.class);
        pressure.setFieldFunction(s.getFieldFunctionManager().getFunction("Pressure"));
        pressure.getParts().setObjects(b);
        pressure.setPresentationName("MissionPressure" + suffix);
        pressure.setUnits(s.getUnitsManager().getObject("Pa"));
        pressure.createMonitor();
        MassFlowReport flow = s.getReportManager().createReport(MassFlowReport.class);
        flow.getParts().setObjects(b);
        flow.setPresentationName("MissionMass" + suffix);
        flow.setUnits(s.getUnitsManager().getObject("kg/s"));
        flow.createMonitor();
    }
    public void execute() {
        Simulation s = getActiveSimulation();
        String output = resolvePath("prepared.sim");
        boolean check = @check@;
        if (!check) {
            if (new File(output).exists() || !s.getRegionManager().getRegions().isEmpty())
                throw new IllegalStateException("Needs an empty session and fresh output");
            s.getImportManager().importMeshFiles(resolvePath("grid.cgns"));
        }
        Region r = s.getRegionManager().getRegions().iterator().next();
        ElementCountReport cells = s.getReportManager().createReport(ElementCountReport.class);
        cells.getParts().setObjects(r);
        if (s.getRegionManager().getRegions().size()!=1 || r.getBoundaryManager().getBoundaries().size()!=3
            || cells.getReportMonitorValue()!=@cells@) throw new IllegalStateException("Unexpected region, patches or cell count");
        PhysicsContinuum pc = r.getPhysicsContinuum();
        if (!check) {
            pc.enable(ThreeDimensionalModel.class);
            pc.enable(SteadyModel.class);
            pc.enable(SingleComponentGasModel.class);
            pc.enable(SegregatedFlowModel.class);
            pc.enable(ConstantDensityModel.class);
            pc.enable(LaminarModel.class);
            pc.getModelManager().getModel(SegregatedFlowModel.class).getUpwindOption().setSelected(FlowUpwindOption.Type.FIRST_ORDER);
            pc.getReferenceValues().get(ReferencePressure.class).setValue(101325.0);
            Material fluid = pc.getModelManager().getModel(SingleComponentGasModel.class).getMaterial();
            fluid.getMaterialProperties().getMaterialProperty(ConstantDensityProperty.class)
                .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).setValue(1.2);
            fluid.getMaterialProperties().getMaterialProperty(DynamicViscosityProperty.class)
                .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).setValue(1.8e-5);
        }
        Boundary inlet = r.getBoundaryManager().getBoundary("inlet");
        Boundary outlet = r.getBoundaryManager().getBoundary("outlet");
        if (!(r.getBoundaryManager().getBoundary("Wall").getBoundaryType() instanceof WallBoundary))
            throw new IllegalStateException("Expected wall");
        if (!check) {
            inlet.setBoundaryType(InletBoundary.class);
            inlet.getValues().get(VelocityMagnitudeProfile.class).getMethod(ConstantScalarProfileMethod.class).getQuantity().setValue(@speed@);
            outlet.setBoundaryType(PressureBoundary.class);
            outlet.getValues().get(StaticPressureProfile.class).getMethod(ConstantScalarProfileMethod.class).getQuantity().setValue(0.0);
            reports(s, inlet, "In");
            reports(s, outlet, "Out");
        }
        Material air = pc.getModelManager().getModel(SingleComponentGasModel.class).getMaterial();
        if (!(inlet.getBoundaryType() instanceof InletBoundary)
            || !(outlet.getBoundaryType() instanceof PressureBoundary)
            || pc.getModelManager().hasModel(SteadyModel.class) == null
            || pc.getModelManager().hasModel(ConstantDensityModel.class) == null
            || pc.getModelManager().hasModel(LaminarModel.class) == null
            || pc.getModelManager().hasModel(SegregatedFlowModel.class) == null
            || s.getSimulationIterator().getCurrentIteration()!=0)
            throw new IllegalStateException("Unexpected physics or boundary types");
        equal(inlet.getValues().get(VelocityMagnitudeProfile.class).getMethod(ConstantScalarProfileMethod.class).getQuantity().getRawValue(), @speed@);
        equal(outlet.getValues().get(StaticPressureProfile.class).getMethod(ConstantScalarProfileMethod.class).getQuantity().getRawValue(), 0);
        equal(air.getMaterialProperties().getMaterialProperty(ConstantDensityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).getQuantity().getRawValue(), 1.2);
        equal(air.getMaterialProperties().getMaterialProperty(DynamicViscosityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).getQuantity().getRawValue(), 1.8e-5);
        if (!check) s.saveState(output);
        try {
            java.nio.file.Files.writeString(java.nio.file.Paths.get(resolvePath(check ? "confirmed.txt" : "built.txt")),
                "air:@cells@:@speed@", java.nio.file.StandardOpenOption.CREATE_NEW);
        } catch (java.io.IOException ex) { throw new IllegalStateException(ex); }
    }
    private void equal(double a, double b) {
        if (!Double.isFinite(a) || Math.abs(a-b)>1e-10) throw new IllegalStateException("Setup mismatch " + a);
    }
}
