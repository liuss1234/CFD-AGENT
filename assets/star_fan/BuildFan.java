package macro;

import java.io.File;
import java.util.*;
import star.common.*;
import star.base.report.*;
import star.flow.*;
import star.motion.*;
import star.material.*;
import star.turbulence.*;
import star.keturb.*;
import star.metrics.ThreeDimensionalModel;
import star.segregatedflow.SegregatedFlowModel;

public class BuildFan extends StarMacro {
    private Simulation sim;
    private final Map<String,Boundary> patches = new HashMap<>();
    private void check(boolean valid, String reason) {
        if (!valid) throw new IllegalStateException(reason);
    }
    private Boundary patch(String name) {
        return Objects.requireNonNull(patches.get(name), name);
    }
    private void profile(ScalarProfile p, double v) {
        p.getMethod(ConstantScalarProfileMethod.class).getQuantity().setValue(v);
    }
    private void flowReports(Boundary b, String side) {
        for (String field : new String[]{"Pressure","TotalPressure"}) {
            AreaAverageReport p = sim.getReportManager().createReport(AreaAverageReport.class);
            p.setFieldFunction(Objects.requireNonNull(sim.getFieldFunctionManager().getFunction(field), field));
            p.getParts().setObjects(b);
            p.setPresentationName(field + side);
            p.setUnits(sim.getUnitsManager().getObject("Pa"));
            p.createMonitor();
        }
        MassFlowReport m = sim.getReportManager().createReport(MassFlowReport.class);
        m.getParts().setObjects(b);
        m.setPresentationName("Mass" + side);
        m.setUnits(sim.getUnitsManager().getObject("kg/s"));
        m.createMonitor();
    }
    public void execute() {
        sim = getActiveSimulation();
        check(!new File(resolvePath("prepared.sim")).exists(), "EXISTS");
        check(sim.getRegionManager().getRegions().isEmpty(), "NEW_SESSION_REQUIRED");
        sim.getImportManager().importMeshFiles(resolvePath("fan.msh"));
        Region rotor = sim.getRegionManager().getRegion("@rotor@");
        PhysicsContinuum pc = rotor.getPhysicsContinuum();
        for (Region r : sim.getRegionManager().getRegions()) {
            if (!pc.equals(r.getPhysicsContinuum())) r.setPhysicsContinuum(pc);
            for (Boundary b : r.getBoundaryManager().getBoundaries()) {
                check(patches.put(b.getPresentationName(), b)==null,"DUPLICATE_BOUNDARY");
            }
        }
        check(patches.size()==20,"BOUNDARY_COUNT");
        ElementCountReport count = sim.getReportManager().createReport(ElementCountReport.class);
        // ZONE_CHECKS
        pc.enable(ThreeDimensionalModel.class);
        pc.enable(SteadyModel.class);
        pc.enable(SingleComponentGasModel.class);
        pc.enable(SegregatedFlowModel.class);
        pc.enable(ConstantDensityModel.class);
        pc.enable(TurbulentModel.class);
        pc.enable(RansTurbulenceModel.class);
        pc.enable(KEpsilonTurbulence.class);
        pc.enable(RkeTwoLayerTurbModel.class);
        pc.enable(KeTwoLayerAllYplusWallTreatment.class);
        pc.getModelManager().getModel(SegregatedFlowModel.class).getUpwindOption().setSelected(FlowUpwindOption.Type.SECOND_ORDER);
        pc.getReferenceValues().get(ReferencePressure.class).setValue(@p_ref@);
        Material air = pc.getModelManager().getModel(SingleComponentGasModel.class).getMaterial();
        air.getMaterialProperties().getMaterialProperty(ConstantDensityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).setValue(@density@);
        air.getMaterialProperties().getMaterialProperty(DynamicViscosityProperty.class)
            .getMaterialPropertyMethod(ConstantMaterialPropertyMethod.class).setValue(@viscosity@);
        sim.println("L04 physics");
        pc.getInitialConditions().get(KeTurbSpecOption.class).setSelected(KeTurbSpecOption.Type.K_EPSILON);
        profile(pc.getInitialConditions().get(TurbulentKineticEnergyProfile.class),@k@);
        profile(pc.getInitialConditions().get(TurbulentDissipationRateProfile.class),@epsilon@);
        RotatingReferenceFrame frame = ((ReferenceFrameManager)sim.getReferenceFrameManager()).createReferenceFrame(RotatingReferenceFrame.class,"RotorMRF");
        frame.getAxisDirection().setComponents(@axis@);
        frame.getAxisOrigin().setComponents(0,0,0);
        frame.getRotationRate().setValue(@omega@);
        rotor.getValues().get(MotionSpecification.class).setReferenceFrame(frame);
        sim.println("L04 rotor "+frame.getRotationRate());
        Boundary in = patch("@inlet@"), out = patch("@outlet@");
        in.setBoundaryType(StagnationBoundary.class);
        profile(in.getValues().get(TotalPressureProfile.class),@total_pa@);
        out.setBoundaryType(MassFlowBoundary.class);
        profile(out.getValues().get(MassFlowRateProfile.class),-@density@*@fixed_m3_s@);
        for (Boundary b : new Boundary[]{in,out}) {
            b.getConditions().get(KeTurbSpecOption.class).setSelected(KeTurbSpecOption.Type.INTENSITY_VISCOSITY_RATIO);
            profile(b.getValues().get(TurbulenceIntensityProfile.class),@intensity@);
            profile(b.getValues().get(TurbulentViscosityRatioProfile.class),@viscosity_ratio@);
        }
        // FRAME_CHECKS
        sim.println("L04 boundaries");
        for (String[] pair : new String[][]{@pairs@}) {
            BoundaryInterface link = sim.getInterfaceManager().createBoundaryInterface(patch(pair[0]),patch(pair[1]),pair[0]);
            sim.println("L04 interface "+link+" "+link.getInterfaceType());
        }
        flowReports(in,"In");
        flowReports(out,"Out");
        MomentReport z = sim.getReportManager().createReport(MomentReport.class);
        z.getParts().setObjects(@moment@);
        z.getDirection().setComponents(0,0,1);
        z.getOrigin().setComponents(0,0,0);
        z.setPresentationName("Mz");
        z.createMonitor();
        sim.saveState(resolvePath("prepared.sim"));
        sim.println("L04 prepared");
    }
}
