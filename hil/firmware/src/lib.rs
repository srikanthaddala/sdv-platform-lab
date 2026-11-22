//! Board support and wire protocol shared by the ECU firmware images. Runs on an STM32H753 (Cortex-M7), emulated by
//! Renode. The control logic itself lives in `bms-logic`, and the authentication in `secoc-core`, both shared with the
//! host-side tests of the gateway.
#![no_std]

use core::num::{NonZeroU16, NonZeroU8};
use fdcan::config::{DataBitTiming, FrameTransmissionConfig, NominalBitTiming};
use fdcan::filter::{StandardFilter, StandardFilterSlot};
use fdcan::frame::{FrameFormat, TxFrameHeader};
use fdcan::id::{Id, StandardId};
use fdcan::{FdCan, NormalOperationMode};
use stm32h7xx_hal::can::Can;
use stm32h7xx_hal::delay::Delay;
use stm32h7xx_hal::{pac, prelude::*, rcc::rec, serial};

pub use stm32h7xx_hal;

/// CAN ids from spec/platform.yaml.
pub const ID_BMS_PLANT: u32 = 0x1A8;
pub const ID_BMS_CAL: u32 = 0x1C0;
pub const ID_BMS_LIMITS: u32 = 0x1B0;

/// Valid CAN-FD data lengths for the three messages once SecOC adds 4 bytes: 8+4, 8+4 and 6+4 padded to 12.
pub const FRAME_LEN: usize = 12;
pub const PAYLOAD_PLANT: usize = 8;
pub const PAYLOAD_CAL: usize = 8;
pub const PAYLOAD_LIMITS: usize = 6;

pub type Bus = FdCan<Can<pac::FDCAN1>, NormalOperationMode>;
pub type Log = serial::Tx<pac::USART3>;

pub struct Board {
    pub can: Bus,
    pub log: Log,
    pub delay: Delay,
}

pub fn init() -> Board {
    let dp = pac::Peripherals::take().unwrap();
    let cp = cortex_m::Peripherals::take().unwrap();
    let pwrcfg = dp.PWR.constrain().freeze();
    let ccdr = dp.RCC.constrain().freeze(pwrcfg, &dp.SYSCFG);

    // Console on USART3 (the board's virtual COM port, PD8/PD9).
    let gpiod = dp.GPIOD.split(ccdr.peripheral.GPIOD);
    let tx = gpiod.pd8.into_alternate();
    let rx = gpiod.pd9.into_alternate();
    let serial = dp.USART3.serial((tx, rx), 115_200.bps(), ccdr.peripheral.USART3, &ccdr.clocks).unwrap();
    let (log, _rx) = serial.split();

    let delay = cp.SYST.delay(ccdr.clocks);

    // CAN-FD 500 kbit/s nominal, 1 Mbit/s data. The emulator routes whole frames, the timing is for the real silicon.
    let prec = ccdr.peripheral.FDCAN.kernel_clk_mux(rec::FdcanClkSel::Hse);
    let mut can = dp.FDCAN1.fdcan_unchecked(prec);
    can.set_protocol_exception_handling(false);
    can.set_nominal_bit_timing(NominalBitTiming {
        prescaler: NonZeroU16::new(4).unwrap(),
        seg1: NonZeroU8::new(13).unwrap(),
        seg2: NonZeroU8::new(2).unwrap(),
        sync_jump_width: NonZeroU8::new(1).unwrap(),
    });
    can.set_data_bit_timing(DataBitTiming {
        prescaler: NonZeroU8::new(2).unwrap(),
        seg1: NonZeroU8::new(13).unwrap(),
        seg2: NonZeroU8::new(2).unwrap(),
        sync_jump_width: NonZeroU8::new(1).unwrap(),
        transceiver_delay_compensation: true,
    });
    can.set_standard_filter(StandardFilterSlot::_0, StandardFilter::accept_all_into_fifo0());
    let cfg = can.get_config().set_frame_transmit(FrameTransmissionConfig::AllowFdCanAndBRS);
    can.apply_config(cfg);
    let can = can.into_normal();
    Board { can, log, delay }
}

/// Send a CAN-FD frame with bit-rate switching.
pub fn send(can: &mut Bus, id: u32, data: &[u8]) {
    let header = TxFrameHeader {
        len: data.len() as u8,
        frame_format: FrameFormat::Fdcan,
        id: Id::Standard(StandardId::new(id as u16).unwrap()),
        bit_rate_switching: true,
        marker: None,
    };
    let _ = nb::block!(can.transmit(header, data));
}

/// Poll FIFO0 once. Returns the standard id and data length of a received frame, with the data in `buf`.
pub fn poll(can: &mut Bus, buf: &mut [u8; 64]) -> Option<(u32, usize)> {
    match can.receive0(buf) {
        Ok(r) => {
            let info = r.unwrap();
            match info.id {
                Id::Standard(s) => Some((s.as_raw() as u32, info.len as usize)),
                Id::Extended(_) => None,
            }
        }
        Err(_) => None,
    }
}

/// Big-endian helpers for the spec layouts.
pub fn be_u16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
pub fn be_i16(b: &[u8]) -> i16 {
    i16::from_be_bytes([b[0], b[1]])
}
