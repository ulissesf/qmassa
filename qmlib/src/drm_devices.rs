use std::collections::HashMap;
use std::cell::RefCell;
use std::fmt;
use std::fs;
use std::path::Path;
use std::rc::{Rc, Weak};

use anyhow::{bail, Result};
use log::{debug, info, warn};
use serde::{Deserialize, Serialize};

use crate::hwmon::Hwmon;
use crate::drm_clients::{DrmClients, DrmClientInfoMap, DrmClientInfoMapRef};
use crate::drm_drivers::{self, DrmDriver};


#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VirtFn
{
    NoVirt,
    SriovPF,
    SriovVF,
    VFIO,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrmDeviceType
{
    Unknown,
    Integrated(VirtFn),
    Discrete(VirtFn),
}

impl DrmDeviceType
{
    pub fn is_discrete(&self) -> bool
    {
        matches!(self, DrmDeviceType::Discrete(_))
    }

    pub fn is_integrated(&self) -> bool
    {
        matches!(self, DrmDeviceType::Integrated(_))
    }
}

impl fmt::Display for DrmDeviceType
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result
    {
        let sriovfn = match *self {
            DrmDeviceType::Discrete(sfn) => {
                write!(f, "Discrete")?;
                sfn
            },
            DrmDeviceType::Integrated(sfn) => {
                write!(f, "Integrated")?;
                sfn
            },
            DrmDeviceType::Unknown => {
                write!(f, "Unknown")?;
                VirtFn::NoVirt
            }
        };

        match sriovfn {
            VirtFn::SriovPF => write!(f, " (PF)"),
            VirtFn::SriovVF => write!(f, " (VF)"),
            VirtFn::VFIO => write!(f, " (VFIO)"),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrmDeviceThrottleReasons
{
    pub pl1: bool,
    pub pl2: bool,
    pub pl4: bool,
    pub prochot: bool,
    pub ratl: bool,
    pub thermal: bool,
    pub vr_tdc: bool,
    pub vr_thermalert: bool,
    pub status: bool
}

impl DrmDeviceThrottleReasons
{
    pub fn new() -> DrmDeviceThrottleReasons
    {
        DrmDeviceThrottleReasons {
            pl1: false,
            pl2: false,
            pl4: false,
            prochot: false,
            ratl: false,
            thermal: false,
            vr_tdc: false,
            vr_thermalert: false,
            status: false,
        }
    }
}

impl Default for DrmDeviceThrottleReasons
{
    fn default() -> DrmDeviceThrottleReasons
    {
        DrmDeviceThrottleReasons::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrmDeviceFreqLimits
{
    pub name: String,
    pub minimum: u64,
    pub efficient: u64,
    pub maximum: u64,
}

impl DrmDeviceFreqLimits
{
    pub fn new() -> DrmDeviceFreqLimits
    {
        DrmDeviceFreqLimits {
            name: String::new(),
            minimum: 0,
            efficient: 0,
            maximum: 0,
        }
    }
}

impl Default for DrmDeviceFreqLimits
{
    fn default() -> DrmDeviceFreqLimits
    {
        DrmDeviceFreqLimits::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrmDeviceFreqs
{
    pub min_freq: u64,
    pub cur_freq: u64,
    pub act_freq: u64,
    pub max_freq: u64,
    pub throttle_reasons: DrmDeviceThrottleReasons,
}

impl DrmDeviceFreqs
{
    pub fn new() -> DrmDeviceFreqs
    {
        DrmDeviceFreqs {
            min_freq: 0,
            cur_freq: 0,
            act_freq: 0,
            max_freq: 0,
            throttle_reasons: DrmDeviceThrottleReasons::new(),
        }
    }
}

impl Default for DrmDeviceFreqs
{
    fn default() -> DrmDeviceFreqs
    {
        DrmDeviceFreqs::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrmDevicePower
{
    pub gpu_cur_power: f64,
    pub pkg_cur_power: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrmDeviceMemInfo
{
    pub smem_total: u64,
    pub smem_used: u64,
    pub vram_total: u64,
    pub vram_used: u64,
}

impl DrmDeviceMemInfo
{
    pub fn new() -> DrmDeviceMemInfo
    {
        DrmDeviceMemInfo {
            smem_total: 0,
            smem_used: 0,
            vram_total: 0,
            vram_used: 0,
        }
    }
}

impl Default for DrmDeviceMemInfo
{
    fn default() -> DrmDeviceMemInfo
    {
        DrmDeviceMemInfo::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrmDeviceTemperature
{
    pub name: String,
    pub temp: f64,
}

impl DrmDeviceTemperature
{
    pub fn from_hwmon(hwmon: &Hwmon) -> Result<Vec<DrmDeviceTemperature>>
    {
        let mut temps = Vec::new();

        let slist = hwmon.sensors("temp");
        for sensor in slist.iter() {
            if !sensor.has_item("input") {
                continue;
            }

            let name = if sensor.label.is_empty() {
                sensor.stype["temp".len()..].to_string()
            } else {
                sensor.label.clone()
            };
            let temp_u64 = hwmon.read_sensor(&sensor.stype, "input")?;

            temps.push(DrmDeviceTemperature {
                name,
                temp: temp_u64 as f64 / 1000.0,
            });
        }
        temps.sort_by(|a, b| a.name.cmp(&b.name));

        Ok(temps)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrmDeviceFan
{
    pub name: String,
    pub speed: u64,
}

impl DrmDeviceFan
{
    pub fn from_hwmon(hwmon: &Hwmon) -> Result<Vec<DrmDeviceFan>>
    {
        let mut fans = Vec::new();

        let slist = hwmon.sensors("fan");
        for sensor in slist.iter() {
            if !sensor.has_item("input") {
                continue;
            }

            let name = if sensor.label.is_empty() {
                sensor.stype["fan".len()..].to_string()
            } else {
                sensor.label.clone()
            };
            let speed = hwmon.read_sensor(&sensor.stype, "input")?;

            fans.push(DrmDeviceFan { name, speed, });
        }
        fans.sort_by(|a, b| a.name.cmp(&b.name));

        Ok(fans)
    }
}

pub const DRM_DEVNODE_MAJOR: u32 = 226;

#[derive(Debug)]
#[allow(dead_code)]
pub struct DeviceNodeInfo
{
    pub devnode: String,
    pub major: u32,
    pub minor: u32,
}

impl DeviceNodeInfo
{
    fn from_major(devnode: String, devnum: u64,
        major: u32, major_str: &str) -> Result<DeviceNodeInfo>
    {
        let mj = libc::major(devnum);
        let mn = libc::minor(devnum);

        if major > 0 && mj != major {
            bail!("Expected {} major {:?} but found {:?} for {:?}",
                major_str, major, mj, devnode);
        }

        Ok(DeviceNodeInfo {
            devnode,
            major: mj,
            minor: mn,
        })
    }

    fn from_drm(devnode: String, devnum: u64) -> Result<DeviceNodeInfo>
    {
        DeviceNodeInfo::from_major(
            devnode, devnum, DRM_DEVNODE_MAJOR, "DRM")
    }

    fn from(devnode: String, devnum: u64) -> Result<DeviceNodeInfo>
    {
        DeviceNodeInfo::from_major(devnode, devnum, 0, "")
    }
}

#[derive(Debug)]
pub struct DrmDeviceInfo
{
    pub pci_dev: String,                // sysname or PCI_SLOT_NAME in udev
    pub vendor_id: String,
    pub vendor: String,
    pub device_id: String,
    pub device: String,
    pub revision: String,
    pub drv_name: String,
    pub dev_nodes: Vec<DeviceNodeInfo>,
    pub dev_type: DrmDeviceType,
    pub freq_limits: Vec<DrmDeviceFreqLimits>,
    pub freqs: Vec<DrmDeviceFreqs>,
    pub power: Option<DrmDevicePower>,
    pub mem_info: Option<DrmDeviceMemInfo>,
    engs_utilization: HashMap<String, f64>,
    pub temps: Vec<DrmDeviceTemperature>,
    pub fans: Vec<DrmDeviceFan>,
    driver: Option<Rc<RefCell<dyn DrmDriver>>>,
    drm_clis: Option<DrmClientInfoMapRef>,
}

impl Default for DrmDeviceInfo
{
    fn default() -> DrmDeviceInfo
    {
        DrmDeviceInfo {
            pci_dev: String::new(),
            vendor_id: String::new(),
            vendor: String::new(),
            device_id: String::new(),
            device: String::new(),
            revision: String::new(),
            drv_name: String::new(),
            dev_nodes: Vec::new(),
            dev_type: DrmDeviceType::Unknown,
            freq_limits: Vec::new(),
            freqs: Vec::new(),
            power: None,
            mem_info: None,
            engs_utilization: HashMap::new(),
            temps: Vec::new(),
            fans: Vec::new(),
            driver: None,
            drm_clis: None,
        }
    }
}

impl DrmDeviceInfo
{
    pub fn eng_utilization(&self, eng: &String) -> f64
    {
        if !self.engs_utilization.is_empty()
            && self.engs_utilization.contains_key(eng) {
            return self.engs_utilization[eng];
        }

        0.0
    }

    pub fn engines(&self) -> Vec<String>
    {
        let mut engs = Vec::new();

        if !self.engs_utilization.is_empty() {
            engs = self.engs_utilization.keys().cloned()
                .collect();
            engs.sort();
        }

        engs
    }

    pub fn clients(&self) -> Option<Weak<RefCell<DrmClientInfoMap>>>
    {
        if let Some(vref) = &self.drm_clis {
            return Some(Rc::downgrade(vref));
        }

        None
    }

    pub fn refresh(&mut self) -> Result<()>
    {
        // reset engines usage data
        self.engs_utilization.drain();

        // update usage data from specific driver
        if let Some(drv_ref) = &self.driver {
            let mut drv_b = drv_ref.borrow_mut();

            // note: dev_type and freq_limits don't change

            self.freqs = drv_b.freqs()?;
            self.power = drv_b.power()?;
            self.mem_info = drv_b.mem_info()?;
            self.engs_utilization = drv_b.engs_utilization()?;
            self.temps = drv_b.temps()?;
            self.fans = drv_b.fans()?;
        }

        Ok(())
    }

    fn update_engs_utilization(&mut self)
    {
        // if no driver was found or it doesn't provide engines usage data,
        // fall back to adding up utilization from DRM clients list
        if self.engs_utilization.is_empty() {
            if let Some(vref) = &self.drm_clis {
                let clis_b = vref.borrow();

                for cli in clis_b.values() {
                    for en in cli.engines() {
                        let ut = cli.eng_utilization(en);
                        self.engs_utilization
                            .entry(en.clone())
                            .and_modify(|tot| *tot += ut)
                            .or_insert(ut);
                    }
                }

                for (en, tot) in self.engs_utilization.iter_mut() {
                    if *tot > 100.0 {
                        warn!("{}: engine {:?} utilization at {:?}, clamped to 100%.",
                            self.pci_dev, en, tot);
                        *tot = 100.0;
                    }
                }
            }
        }
    }

    pub fn has_driver(&self) -> bool
    {
        self.driver.is_some()
    }

    fn is_drm_vfio(&self) -> bool
    {
        if self.dev_nodes.is_empty() {
            return false;
        }

        let dn = Path::new(&self.dev_nodes[0].devnode)
            .file_name().unwrap()
            .to_str().unwrap();
        let dev_path = Path::new("/sys/class/vfio-dev")
            .join(dn)
            .join("device");
        let physfn_path = dev_path
            .join("physfn");
        let drm_path = physfn_path
            .join("drm");

        dev_path.is_symlink() && physfn_path.is_symlink() && drm_path.is_dir()
    }
}

#[derive(Debug)]
pub struct DrmDevices
{
    infos: HashMap<String, DrmDeviceInfo>,
    qmclis: Option<DrmClients>,
}

impl DrmDevices
{
    pub fn device_info(&self, dev: &String) -> Option<&DrmDeviceInfo>
    {
        self.infos.get(dev)
    }

    pub fn devices(&self) -> Vec<&String>
    {
        let mut res: Vec<&String> = self.infos.keys().collect::<Vec<&_>>();
        res.sort();

        res
    }

    pub fn is_empty(&self) -> bool
    {
        self.infos.is_empty()
    }

    pub fn refresh(&mut self) -> Result<()>
    {
        // assumes devices don't vanish, so just update their driver-specific
        // dynamic information (e.g. mem info, engines, freqs, power, ...)
        for di in self.infos.values_mut() {
            di.refresh()?;
        }

        // update DRM clients information (if possible)
        if let Some(clis) = &mut self.qmclis {
            clis.refresh()?;

            for di in self.infos.values_mut() {
                di.drm_clis = clis.device_clients(&di.pci_dev);
                if let Some(drv_ref) = &di.driver {
                    let drv_wref = Rc::downgrade(drv_ref);
                    clis.set_dev_clients_driver(&di.pci_dev, drv_wref);
                }
            }
        }

        // check & update engs utilization from DRM clients if needed
        for di in self.infos.values_mut() {
            di.update_engs_utilization();
        }

        debug!("DRM Devices: {:#?}", self.infos);

        Ok(())
    }

    pub fn set_clients_pid_tree(&mut self, at_pid: &str) -> Result<()>
    {
        self.qmclis = Some(DrmClients::from_pid_tree(at_pid)?);

        Ok(())
    }

    fn new() -> DrmDevices
    {
        DrmDevices {
            infos: HashMap::new(),
            qmclis: None,
        }
    }

    fn vendor_name(vendor_id: &str) -> String
    {
        if let Ok(hwdb) = udev::Hwdb::new() {
            let id = u32::from_str_radix(vendor_id, 16).unwrap();
            let modalias = format!("pci:v{:08X}*", id);

            if let Some(res) = hwdb.query_one(modalias,
                "ID_VENDOR_FROM_DATABASE".to_string()) {
                return res.to_str().unwrap().to_string();
            }
        }

        vendor_id.to_owned()
    }

    fn device_name(vendor_id: &str, device_id: &str) -> String
    {
        if let Ok(hwdb) = udev::Hwdb::new() {
            let vid = u32::from_str_radix(vendor_id, 16).unwrap();
            let did = u32::from_str_radix(device_id, 16).unwrap();
            let modalias = format!("pci:v{:08X}d{:08X}*", vid, did);

            if let Some(res) = hwdb.query_one(modalias,
                "ID_MODEL_FROM_DATABASE".to_string()) {
                return res.to_str().unwrap().to_string();
            }
        }

        device_id.to_owned()
    }

    fn devices_from_udev(
        dev_slots: &Vec<&str>,
        mut udev_enum: udev::Enumerator,
        devnodeinfo_from: fn(String, u64) -> Result<DeviceNodeInfo>
    ) -> Result<HashMap<String, DrmDeviceInfo>>
    {
        let mut devs = HashMap::new();

        for d in udev_enum.scan_devices()? {
            let pdev = d.parent().unwrap();
            let sysname = pdev.sysname().to_str().unwrap().to_string();

            if sysname.contains("display-subsystem") {
                continue;
            }

            if !dev_slots.is_empty() &&
                !dev_slots.iter().any(|&ds| ds == sysname) {
                continue;
            }

            let vendor_id: String;
            let vendor: String;
            let device_id: String;
            let device: String;
            let revision: String;

            if !devs.contains_key(&sysname) {
                if let Some(pciid) = pdev.property_value("PCI_ID") {
                    let pciid = pciid.to_str().unwrap();

                    vendor_id = String::from(&pciid[0..4]);
                    vendor = DrmDevices::vendor_name(&vendor_id);

                    device_id = String::from(&pciid[5..9]);
                    device = DrmDevices::device_name(&vendor_id, &device_id);

                    let rev_str = pdev.attribute_value("revision")
                        .unwrap().to_str().unwrap();
                    revision = if let Some(rev) = rev_str.strip_prefix("0x") {
                        String::from(rev)
                    } else {
                        String::from(rev_str)
                    };
                } else {
                    // not a PCI device
                    vendor_id = String::new();
                    vendor = String::new();
                    device_id = String::new();
                    device = String::new();
                    revision = String::new();
                };

                let drv_name = pdev.driver().unwrap()
                    .to_str().unwrap().to_string();

                let ndinf = DrmDeviceInfo {
                    pci_dev: sysname.clone(),
                    vendor_id,
                    vendor,
                    device_id,
                    device,
                    revision,
                    drv_name,
                    ..Default::default()
                };
                devs.insert(sysname.clone(), ndinf);
            }

            let devnode = d.devnode().unwrap().to_str().unwrap().to_string();
            let devnum = d.devnum().unwrap();
            let minf = devnodeinfo_from(devnode, devnum)?;

            let dinf = devs.get_mut(&sysname).unwrap();
            dinf.dev_nodes.push(minf);
        }

        Ok(devs)
    }

    pub fn find_devices(dev_slots: &Vec<&str>,
        drv_opts: &HashMap<&str, Vec<&str>>) -> Result<DrmDevices>
    {
        let mut qmds = DrmDevices::new();

        // find DRM devices
        let mut drm_enum = udev::Enumerator::new()?;
        drm_enum.match_subsystem("drm")?;
        drm_enum.match_property("DEVNAME", "/dev/dri/*")?;

        qmds.infos = DrmDevices::devices_from_udev(
            dev_slots, drm_enum, DeviceNodeInfo::from_drm)?;

        // find VFIO devices
        let mut vfio_enum = udev::Enumerator::new()?;
        vfio_enum.match_subsystem("vfio-dev")?;
        vfio_enum.match_property("DEVNAME", "/dev/vfio/devices/*")?;

        let vfio_devs = DrmDevices::devices_from_udev(
            dev_slots, vfio_enum, DeviceNodeInfo::from)?;

        for (dname, dinfo) in vfio_devs.into_iter() {
            if qmds.infos.contains_key(&dname) {
                warn!("Found {:?} on both DRM and VFIO, ignoring VFIO.",
                    dname);
                continue;
            }
            if !dinfo.is_drm_vfio() {
                debug!("INF: VFIO device {:?} not for DRM physfn, ignoring.",
                    dname);
                continue;
            }
            qmds.infos.insert(dname, dinfo);
        }

        // initialize drivers and log devices found
        for dinf in qmds.infos.values_mut() {
            let dopts = drv_opts.get(dinf.drv_name.as_str());

            // a driver backend can fail to initialize -- don't
            // let that abort discovery of every other device
            match drm_drivers::driver_from(dinf, dopts) {
                Ok(Some(drv_ref)) => {
                    let dref = drv_ref.clone();
                    let mut drv_b = dref.borrow_mut();

                    dinf.dev_type = drv_b.dev_type()?;
                    dinf.freq_limits = drv_b.freq_limits()?;
                    dinf.driver = Some(drv_ref);
                },
                Ok(None) => (),
                Err(err) => {
                    warn!("{}: no {:?} driver support: {:?}",
                        dinf.pci_dev, dinf.drv_name, err);
                },
            }
            info!(
                "New device: pci_dev={}, vendor_id={}, vendor={:?}, \
                device_id={}, device={:?}, revision={}, drv_name={}, \
                dev_type={:?}, dev_nodes={:?}",
                dinf.pci_dev, dinf.vendor_id, dinf.vendor,
                dinf.device_id, dinf.device, dinf.revision,
                dinf.drv_name, dinf.dev_type, dinf.dev_nodes
            );
        }

        Ok(qmds)
    }
}

pub fn sysname_from_drm_minor(mn: u32) -> Result<String>
{
    let card = format!("/sys/class/drm/card{}", mn);
    let render = format!("/sys/class/drm/renderD{}", mn);

    let lnk = if Path::new(&card).is_symlink() {
        &card
    } else if Path::new(&render).is_symlink() {
        &render
    } else {
        bail!("No device for DRM minor {:?} in /sys/class/drm", mn);
    };

    let sysname = fs::read_link(Path::new(lnk).join("device"))?
        .file_name().unwrap()
        .to_str().unwrap().to_string();

    Ok(sysname)
}
