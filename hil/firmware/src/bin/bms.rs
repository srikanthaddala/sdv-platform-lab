//! BMS ECU firmware. Receives the plant's measurements (BmsPlant) and calibration (BmsCal), authenticates them with
//! SecOC, runs the shared BMS logic and answers with the current limits (BmsLimits), also authenticated.
#![no_std]
#![no_main]

use bms_logic::{limits, wire, Cal, Inputs};
use core::fmt::Write;
use cortex_m_rt::entry;
use ecu_fw::*;
use panic_halt as _;
use secoc_core::{Rx, Tx, DEMO_KEY, OVERHEAD};

#[entry]
fn main() -> ! {
    let mut b = init();
    let _ = writeln!(b.log, "BMS ready");
    let mut cal = Cal::DEFAULT;
    let mut rx_plant = Rx::new(ID_BMS_PLANT as u16, DEMO_KEY);
    let mut rx_cal = Rx::new(ID_BMS_CAL as u16, DEMO_KEY);
    let mut tx_limits = Tx::new(ID_BMS_LIMITS as u16, DEMO_KEY);
    let (mut alive, mut n, mut rejected) = (0u8, 0u32, 0u32);
    let mut buf = [0u8; 64];
    loop {
        let Some((id, len)) = poll(&mut b.can, &mut buf) else { continue };
        match id {
            ID_BMS_CAL if len >= PAYLOAD_CAL + OVERHEAD => match rx_cal.verify(&buf[..PAYLOAD_CAL + OVERHEAD]) {
                Ok(p) => {
                    cal = Cal {
                        i_dis_max_a: wire::from_raw_u16(be_u16(&p[0..]), wire::CURRENT_LSB_A, 0.0),
                        i_chg_max_a: wire::from_raw_u16(be_u16(&p[2..]), wire::CURRENT_LSB_A, 0.0),
                        t_derate_c: wire::from_raw_u16(be_u16(&p[4..]), wire::TEMP_LSB_C, 0.0),
                        soc_min_pct: wire::from_raw_u16(be_u16(&p[6..]), wire::PCT_LSB, 0.0),
                    };
                }
                Err(_) => rejected += 1,
            },
            ID_BMS_PLANT if len >= PAYLOAD_PLANT + OVERHEAD => match rx_plant.verify(&buf[..PAYLOAD_PLANT + OVERHEAD]) {
                Ok(p) => {
                    let temp = wire::from_raw_u16(be_u16(&p[0..]), wire::TEMP_LSB_C, wire::TEMP_OFFSET_C);
                    let soc = wire::from_raw_u16(be_u16(&p[6..]), wire::PCT_LSB, 0.0);
                    let l = limits(&cal, &Inputs { cell_max_c: temp, soc_pct: soc });
                    alive = alive.wrapping_add(1);
                    let mut payload = [0u8; PAYLOAD_LIMITS];
                    payload[0..2].copy_from_slice(&wire::to_raw_u16(l.dis_a, wire::CURRENT_LSB_A, 0.0).to_be_bytes());
                    payload[2..4].copy_from_slice(&wire::to_raw_u16(l.chg_a, wire::CURRENT_LSB_A, 0.0).to_be_bytes());
                    payload[4] = (l.derate / wire::DERATE_LSB + 0.5) as u8;
                    payload[5] = alive;
                    let mut frame = [0u8; FRAME_LEN];
                    tx_limits.protect_into(&payload, &mut frame).unwrap();
                    send(&mut b.can, ID_BMS_LIMITS, &frame);
                    n += 1;
                    if n % 50 == 0 {
                        let _ = writeln!(b.log, "BMS n={} temp={:.1} dis={:.1} chg={:.1} derate={:.2} rejected={}", n, temp, l.dis_a, l.chg_a, l.derate, rejected);
                    }
                }
                Err(_) => {
                    rejected += 1;
                    if rejected % 50 == 1 {
                        let _ = writeln!(b.log, "BMS rejected plant frame, total={}", rejected);
                    }
                }
            },
            _ => {}
        }
    }
}
