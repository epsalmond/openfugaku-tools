//! Throwaway: read the SD-boot diagnostic words from a live service-mode
//! camera to establish whether the CURRENT power cycle booted from the SD card
//! (handoff word, FMRP report, December timing marks) or from internal flash
//! (strap bits), and whether DRAM holds the stock OS image.
//!
//! Read-only except arming the debug byte (RAM-only, reversible). Closes the
//! session on every path.
use fujimod_usb::{
    connection::{self, Connection, DeviceFilter, TransferOptions},
    ff80::commands::{
        configuration::ConfigurationView,
        memory::{Address, DebugMemoryLimits, MemoryRange},
    },
    operations::{configuration, memory},
};
use std::{num::NonZeroU32, time::Duration};

const GUARD_OFFSET: u32 = 163; // 0xa3
const DEBUG_OFFSET: u32 = 247; // 0xf7

fn main() {
    if let Err(error) = futures_lite::future::block_on(run()) {
        eprintln!("error: {error:?}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let devices = connection::discover(DeviceFilter::Diagnostic).await?;
    let Some(device) = devices.first() else {
        return Err("no service-mode camera (04cb:ff80) found".into());
    };
    eprintln!(
        "device {:04x}:{:04x} bus {}",
        device.vendor_id(),
        device.product_id(),
        device.bus_id()
    );
    let interfaces = connection::interfaces(device).await?;
    let Some(interface) = interfaces.first() else {
        return Err("no interface".into());
    };
    let conn = Connection::open(
        device,
        *interface,
        TransferOptions {
            timeout: Duration::from_secs(30),
            max_reply_bytes: NonZeroU32::new(1 << 20).unwrap(),
        },
    )
    .await?;
    let mut session = conn.begin_session(None).await?;
    eprintln!("session begun");

    let config_limit = NonZeroU32::new(256).unwrap();
    let mem_limits = DebugMemoryLimits {
        read: NonZeroU32::new(256).unwrap(),
        write: NonZeroU32::new(256).unwrap(),
    };

    // Arm the debug byte if needed (same pattern as gate_probe).
    let guard =
        configuration::read_byte(&mut session, ConfigurationView::Ram, GUARD_OFFSET, config_limit)
            .await?;
    let debug_before = configuration::read_byte(
        &mut session,
        ConfigurationView::Ram,
        DEBUG_OFFSET,
        config_limit,
    )
    .await?;
    eprintln!("guard [Ram {GUARD_OFFSET}] = {guard}, debug [Ram {DEBUG_OFFSET}] = {debug_before}");
    if debug_before == 0 {
        configuration::write_byte_verified(
            &mut session,
            ConfigurationView::Ram,
            DEBUG_OFFSET,
            1,
            config_limit,
        )
        .await?;
        eprintln!("debug byte armed -> 1");
    }

    let tests: [(&str, u32, u32); 6] = [
        ("DRAM base 0x4000 (stock OS check)", 0x0000_4000, 64),
        ("handoff word 0x1f100 (1 = SD boot ran)", 0x0001_F100, 16),
        ("FMRP report 0x600f00 (SD-boot receipt)", 0x0060_0F00, 32),
        ("Dec timing marks 0x600220..0x60025f", 0x0060_0220, 64),
        ("strap bits 0xff90e000 (SD vs flash)", 0xFF90_E000, 16),
        ("boot-sram 0xff800000 (sanity)", 0xFF80_0000, 16),
    ];

    for (label, address, size) in tests {
        let range =
            MemoryRange::new(Address(address), NonZeroU32::new(size).unwrap()).expect("valid range");
        match memory::read_range(&mut session, range, mem_limits).await {
            Ok(bytes) => {
                let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
                eprintln!("OK   {label}:\n     {}", hex.join(" "));
            }
            Err(error) => eprintln!("FAIL {label}: {error:?}"),
        }
    }

    match session.close().await {
        Ok(_) => eprintln!("session closed"),
        Err(error) => eprintln!("session close failed: {error:?}"),
    }
    Ok(())
}