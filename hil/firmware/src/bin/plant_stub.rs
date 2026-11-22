//! A stand-in for the twin on the bus, for tests that run without the host: it plays the plant of the BMS ECU,
//! ramping the cell temperature and logging the limits the ECU commands.
#![no_std]
#![no_main]

use bms_logic::{wire, Cal};
use core::fmt::Write;
use cortex_m_rt::entry;
use ecu_fw::*;
use panic_halt as _;
use secoc_core::{Rx, Tx, DEMO_KEY, OVERHEAD};
use stm32h7xx_hal::prelude::*;

#[entry]
fn main() -> ! {
    let mut b = init();
    let _ = writeln!(b.log, "PLANT ready");
    let cal = Cal::DEFAULT;
    #[cfg(feature = "bad-key")]
    let plant_key = *b"attacker-key-000";
    #[cfg(not(feature = "bad-key"))]
    let plant_key = DEMO_KEY;
    let mut tx_plant = Tx::new(ID_BMS_PLANT as u16, plant_key);
    let mut tx_cal = Tx::new(ID_BMS_CAL as u16, plant_key);
    let mut rx_limits = Rx::new(ID_BMS_LIMITS as u16, DEMO_KEY);
    let mut buf = [0u8; 64];
    let (mut accepted, mut rejected) = (0u32, 0u32);
    let mut last = (0.0f32, 0.0f32, 0.0f32);
    for tick in 0u32..1000 {
        // cell temperature ramps from 25 C by 0.05 K per 10 ms tick
        let temp = 25.0 + 0.05 * tick as f32;
        let mut p = [0u8; PAYLOAD_PLANT];
        p[0..2].copy_from_slice(&wire::to_raw_u16(temp, wire::TEMP_LSB_C, wire::TEMP_OFFSET_C).to_be_bytes());
        p[2..4].copy_from_slice(&wire::to_raw_u16(388.0, 0.1, 0.0).to_be_bytes());
        p[4..6].copy_from_slice(&wire::to_raw_i16(0.0, 0.1).to_be_bytes());
        p[6..8].copy_from_slice(&wire::to_raw_u16(60.0, wire::PCT_LSB, 0.0).to_be_bytes());
        let mut frame = [0u8; FRAME_LEN];
        tx_plant.protect_into(&p, &mut frame).unwrap();
        send(&mut b.can, ID_BMS_PLANT, &frame);
        if tick % 10 == 0 {
            let mut c = [0u8; PAYLOAD_CAL];
            c[0..2].copy_from_slice(&wire::to_raw_u16(cal.i_dis_max_a, wire::CURRENT_LSB_A, 0.0).to_be_bytes());
            c[2..4].copy_from_slice(&wire::to_raw_u16(cal.i_chg_max_a, wire::CURRENT_LSB_A, 0.0).to_be_bytes());
            c[4..6].copy_from_slice(&wire::to_raw_u16(cal.t_derate_c, wire::TEMP_LSB_C, 0.0).to_be_bytes());
            c[6..8].copy_from_slice(&wire::to_raw_u16(cal.soc_min_pct, wire::PCT_LSB, 0.0).to_be_bytes());
            let mut f = [0u8; FRAME_LEN];
            tx_cal.protect_into(&c, &mut f).unwrap();
            send(&mut b.can, ID_BMS_CAL, &f);
        }
        b.delay.delay_ms(10u16);
        while let Some((id, len)) = poll(&mut b.can, &mut buf) {
            if id == ID_BMS_LIMITS && len >= PAYLOAD_LIMITS + OVERHEAD {
                match rx_limits.verify(&buf[..PAYLOAD_LIMITS + OVERHEAD]) {
                    Ok(p) => {
                        accepted += 1;
                        last = (wire::from_raw_u16(be_u16(&p[0..]), wire::CURRENT_LSB_A, 0.0), wire::from_raw_u16(be_u16(&p[2..]), wire::CURRENT_LSB_A, 0.0), p[4] as f32 * wire::DERATE_LSB);
                    }
                    Err(_) => rejected += 1,
                }
            }
        }
        if tick % 50 == 0 {
            let _ = writeln!(b.log, "LIM tick={} temp={:.1} dis={:.1} chg={:.1} derate={:.2} accepted={} rejected={}", tick, temp, last.0, last.1, last.2, accepted, rejected);
        }
    }
    let _ = writeln!(b.log, "PLANT done accepted={} rejected={}", accepted, rejected);
    loop {}
}
