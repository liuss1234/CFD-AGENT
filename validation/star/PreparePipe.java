package macro;

import java.io.File;
import star.common.*;
import star.base.report.*;
import star.flow.*;
import star.material.*;
import star.metrics.ThreeDimensionalModel;
import star.segregatedflow.SegregatedFlowModel;

/** Regression fixture only: import the validated 5,280-cell SI pipe, not an arbitrary fan. */
public class PreparePipe extends StarMacro {
    private void reports(Simulation s, Boundary b, String suffix) {
        AreaAverageReport pressure = s.getReportManager().createReport(AreaAverageReport.class);
        pressure.setFieldFunction(s.getFieldFunctionManager().getFunction("Pressure"));
        pressure.getParts().setObjects(b);
        pressure.setPresentationName("PipePressure" + suffix);
        pressure.setUnits(s.getUnitsManager().getObject("Pa"));
        pressure.createMonitor();
        MassFlowReport flow = s.getReportManager().createReport(MassFlowReport.class);
        flow.getParts().setObjects(b);
        flow.setPresentationName("PipeMass" + suffix);
        flow.setUnits(s.getUnitsManager().getObject("kg/s"));
        flow.createMonitor();
    }
    public void execute() {
        Simulation s = getActiveSimulation();
        String output = resolvePath("pipe.sim");
        if (new File(output).exists() || !s.getRegionManager().getRegions().isEmpty())
            throw new IllegalStateException("Needs an empty session and fresh output");
        s.getImportManager().importMeshFiles(resolvePath("pipe.cgns"));
        Region r = s.getRegionManager().getRegion("fluid_main");
        ElementCountReport cells = s.getReportManager().createReport(ElementCountReport.class);
        cells.getParts().setObjects(r);
        if (s.getRegionManager().getRegions().size()!=1 || r.getBoundaryManager().getBoundaries().size()!=3
            || cells.getReportMonitorValue()!=5280) throw new IllegalStateException("Not the reference mesh");
        PhysicsContinuum pc = r.getPhysicsContinuum();
        pc.enable(ThreeDimensionalModel.class);
        pc.enable(SteadyModel.class);
        pc.enable(SingleComponentLiquidModel.class);
        pc.enable(SegregatedFlowModel.class);
        pc.enable(ConstantDensityModel.class);
        pc.enable(LaminarModel.class);
        pc.getModelManager().getModel(SegregatedFlowModel.class).getUpwindOption().setSelected(FlowUpwindOption.Type.FIRST_ORDER);
        pc.getReferenceValues().get(ReferencePressure.class).setValue(101325.0);
        Material fluid = pc.getModelManager().getModel(SingleComponentLiquidModel.class).getMaterial();
        fluid.getMaterialProperties().getMaterialProperty(ConstantDensityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).setValue(997.0);
        fluid.getMaterialProperties().getMaterialProperty(DynamicViscosityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).setValue(0.00089);
        Boundary inlet = r.getBoundaryManager().getBoundary("inlet");
        Boundary outlet = r.getBoundaryManager().getBoundary("outlet");
        if (!(r.getBoundaryManager().getBoundary("Wall").getBoundaryType() instanceof WallBoundary))
            throw new IllegalStateException("Expected wall");
        inlet.setBoundaryType(InletBoundary.class);
        inlet.getValues().get(VelocityMagnitudeProfile.class).getMethod(ConstantScalarProfileMethod.class).getQuantity().setValue(0.01);
        outlet.setBoundaryType(PressureBoundary.class);
        outlet.getValues().get(StaticPressureProfile.class).getMethod(ConstantScalarProfileMethod.class).getQuantity().setValue(0.0);
        reports(s, inlet, "In");
        reports(s, outlet, "Out");
        s.saveState(output);
        s.println("LOCAL03_PIPE_READY");
    }
}
