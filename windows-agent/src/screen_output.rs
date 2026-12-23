//! Classify the selected output once per catalog, outside the capture loop.
use super::Display;
use pilot_core::display::{DisplayOutput, OutputKind};
use windows::Win32::{
    Devices::Display::*,
    Foundation::ERROR_SUCCESS,
    Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW},
};

fn classify(id: &str) -> OutputKind {
    if qxl(id) {
        OutputKind::VirtualAdapter
    } else if id.eq_ignore_ascii_case(r"ROOT\PilotIddLab") {
        OutputKind::VirtualMonitor
    } else {
        OutputKind::System
    }
}

pub(super) fn is_qxl(display: Display) -> bool {
    hardware_kind(display) == OutputKind::VirtualAdapter
}

impl DisplayOutput for Display {
    fn kind(&self) -> OutputKind {
        match hardware_kind(*self) {
            OutputKind::System if indirect_virtual(self) => OutputKind::VirtualMonitor,
            kind => kind,
        }
    }
}

// A cloned output with a physical target stays a system display.
fn indirect_virtual(display: &Display) -> bool {
    // SAFETY: bounded buffers are kept alive for the duration of the queries.
    unsafe {
        let (mut n, mut m) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut m) != ERROR_SUCCESS
            || !(1..=128).contains(&n)
            || !(1..=512).contains(&m)
        {
            return false;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut n,
            paths.as_mut_ptr(),
            &mut m,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let mut found = false;
        for p in paths.into_iter().take(n as usize) {
            let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            name.header.size = size_of_val(&name) as u32;
            name.header.adapterId = p.sourceInfo.adapterId;
            name.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut name.header) != 0 {
                return false;
            }
            if name.viewGdiDeviceName == display.device {
                if p.targetInfo.outputTechnology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL
                {
                    return false;
                }
                found = true;
            }
        }
        found
    }
}

#[test]
fn virtual_outputs_are_not_interchangeable() {
    assert_eq!(classify(r"root\PilotIddLab"), OutputKind::VirtualMonitor);
    assert_eq!(classify(r"root\PilotIddLab2"), OutputKind::System);
    assert_eq!(
        classify(r"PCI\VEN_1B36&DEV_0100"),
        OutputKind::VirtualAdapter
    );
    assert_eq!(classify(""), OutputKind::System);
}
fn qxl(device: &str) -> bool {
    let mut parts = device.split('&');
    parts
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case(r"PCI\VEN_1B36"))
        && parts
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("DEV_0100"))
}
fn hardware_kind(display: Display) -> OutputKind {
    // SAFETY: EnumDisplayDevicesW writes to a sized stack buffer.
    unsafe {
        for index in 0..32 {
            let mut device = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if !EnumDisplayDevicesW(None, index, &mut device, 0).as_bool() {
                break;
            }
            if device.DeviceName != display.device {
                continue;
            }
            let id = String::from_utf16_lossy(&device.DeviceID);
            return classify(id.trim_end_matches('\0'));
        }
    }
    OutputKind::System
}

#[test]
fn only_qxl_display_devices() {
    assert!(qxl(r"PCI\VEN_1B36&DEV_0100&SUBSYS_11001AF4&REV_05"));
    assert!(qxl(r"pci\ven_1b36&dev_0100"));
    assert!(!qxl(r"PCI\VEN_1B36&DEV_01001"));
    assert!(!qxl(r"PCI\VEN_1002&DEV_0100"));
    assert!(!qxl(""));
}
