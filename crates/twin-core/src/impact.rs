//! Whole-system impact of a calibration (offline launch and steady state). Port of Phase 1 `impact()`.
use crate::params::Params;
use crate::spec::*;

const V_100_MS: f64 = 27.78;

/// Seconds to reach 100 km/h from standstill at 80 % SOC, 30.0 if it is never reached.
/// This is the kernel the calibration sweep runs millions of times.
pub fn launch_time(i_dis: f64, tq_f: f64, tq_r: f64, v_max_kmh: f64, mass: f64) -> f64 {
    let ocv = PACK_SERIES_CELLS * (CELL_OCV_BASE_V + CELL_OCV_SPAN_V * 0.8);
    let pb = ocv * i_dis / 1000.0;
    let (mut v, mut t) = (0.0_f64, 0.0_f64);
    let dt = 0.005;
    while v < V_100_MS && t < 30.0 {
        let w = v / WHEEL_RADIUS_M * GEAR_RATIO;
        let mut tq = tq_f + tq_r;
        let pm = tq * w / 1000.0;
        if pm / INVERTER_EFF > pb && pm > 0.0 {
            tq = tq * pb * INVERTER_EFF / pm;
        }
        if v * 3.6 >= v_max_kmh {
            tq = 0.0;
        }
        let mut f = tq * GEAR_RATIO / WHEEL_RADIUS_M;
        if f > TRACTION_MU * mass * GRAVITY {
            f = TRACTION_MU * mass * GRAVITY;
        }
        f -= DRAG_CDA * v * v + ROLLING_COEFF * mass * GRAVITY;
        v = 0.0_f64.max(v + f / mass * dt);
        t += dt;
        if tq == 0.0 && f <= 0.0 {
            t = 30.0;
            break;
        }
    }
    t
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImpactRow {
    pub name: &'static str,
    pub unit: &'static str,
    pub value: f64,
    /// +1 when a higher value is better, -1 when lower is better.
    pub better: i8,
}

pub fn impact(p: &Params, mass: f64) -> [ImpactRow; 6] {
    use Key::*;
    let ocv = PACK_SERIES_CELLS * (CELL_OCV_BASE_V + CELL_OCV_SPAN_V * 0.8);
    let pb = ocv * p.get(BMS_I_DIS_MAX) / 1000.0 * INVERTER_EFF;
    let t100 = launch_time(p.get(BMS_I_DIS_MAX), p.get(MCUF_TQ_MAX), p.get(MCUR_TQ_MAX), p.get(VCU_V_MAX), mass);
    let mut vt = 0.0;
    let mut v = 1.0;
    while v < 120.0 {
        let need = (DRAG_CDA * v * v + ROLLING_COEFF * mass * GRAVITY) * v / 1000.0;
        let tqp = (p.get(MCUF_TQ_MAX) + p.get(MCUR_TQ_MAX)) * GEAR_RATIO / WHEEL_RADIUS_M * v / 1000.0;
        if need <= pb.min(tqp) {
            vt = v * 3.6;
        } else {
            break;
        }
        v += 0.25;
    }
    let cons = (DRAG_CDA * V_100_MS.powi(2) + ROLLING_COEFF * mass * GRAVITY) * V_100_MS / 1000.0 / INVERTER_EFF
        + 0.4
        + p.get(TMS_PUMP_DUTY) / 100.0 * 0.6;
    let pc = p.get(OBC_P_MAX).min(p.get(BMS_I_CHG_MAX) * ocv / 1000.0);
    let regen = p.get(ESC_REGEN_MAX).min(p.get(BMS_I_CHG_MAX) * ocv / 1000.0);
    [
        ImpactRow { name: "0-100 km/h", unit: "s", value: t100, better: -1 },
        ImpactRow { name: "Top speed", unit: "km/h", value: p.get(VCU_V_MAX).min(vt), better: 1 },
        ImpactRow { name: "Peak drive power", unit: "kW", value: pb, better: 1 },
        ImpactRow { name: "Max regen", unit: "kW", value: regen, better: 1 },
        ImpactRow { name: "Range at 100 km/h", unit: "km", value: 80.0 * (1.0 - p.get(BMS_SOC_MIN) / 100.0) / cons * 100.0, better: 1 },
        ImpactRow { name: "AC charge 10-80 %", unit: "h", value: 56.0 / (pc * 0.93), better: -1 },
    ]
}
