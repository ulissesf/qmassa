use std::path::{Path, PathBuf};
use std::fs::self;
use std::cell::RefCell;
use std::rc::Rc;

use anyhow::Result;

use crate::drm_drivers::DrmDriver;
use crate::drm_devices::{
    VirtFn, DrmDeviceType, DrmDeviceFreqLimits, DrmDeviceFreqs,
    DrmDeviceTemperature, DrmDeviceInfo
};

#[derive(Debug)]
pub struct DrmDriverPanthor
{
    freqs_dir: PathBuf,
    thermal_zone: Option<PathBuf>,
}

impl DrmDriver for DrmDriverPanthor
{
    fn name(&self) -> &str
    {
        "panthor"
    }

    fn dev_type(&mut self) -> Result<DrmDeviceType>
    {
        Ok(DrmDeviceType::Integrated(VirtFn::NoVirt))
    }

    fn freq_limits(&mut self) -> Result<Vec<DrmDeviceFreqLimits>>
    {
        let fpath = self.freqs_dir.join("min_freq");
        let fstr = fs::read_to_string(&fpath)?;
        let min_val: u64 = fstr.trim_end().parse()?;

        let fpath = self.freqs_dir.join("max_freq");
        let fstr = fs::read_to_string(&fpath)?;
        let max_val: u64 = fstr.trim_end().parse()?;

        Ok(vec![DrmDeviceFreqLimits {
            name: "GPU".to_string(),
            minimum: min_val / 1000000,
            efficient: 0,
            maximum: max_val / 1000000,
        }])
    }

    fn freqs(&mut self) -> Result<Vec<DrmDeviceFreqs>>
    {
        let fpath = self.freqs_dir.join("min_freq");
        let fstr = fs::read_to_string(&fpath)?;
        let min_val: u64 = fstr.trim_end().parse()?;

        let fpath = self.freqs_dir.join("max_freq");
        let fstr = fs::read_to_string(&fpath)?;
        let max_val: u64 = fstr.trim_end().parse()?;

        let fpath = self.freqs_dir.join("cur_freq");
        let fstr = fs::read_to_string(&fpath)?;
        let cur_val: u64 = fstr.trim_end().parse()?;

        let fpath = self.freqs_dir.join("target_freq");
        let fstr = fs::read_to_string(&fpath)?;
        let target_val: u64 = fstr.trim_end().parse()?;

        Ok(vec![DrmDeviceFreqs {
            min_freq: min_val / 1000000,
            cur_freq: target_val / 1000000,
            act_freq: cur_val / 1000000,
            max_freq: max_val / 1000000,
            ..Default::default()
        }])
    }

    fn temps(&mut self) -> Result<Vec<DrmDeviceTemperature>>
    {
        let Some(tz) = &self.thermal_zone else {
            return Ok(Vec::new())
        };
        let tstr = fs::read_to_string(tz.join("temp"))?;
        let temp: u64 = tstr.trim_end().parse()?;

        Ok(vec![DrmDeviceTemperature { name: "GPU".to_string(), temp: temp as f64 / 1000.0 }])
    }
}

impl DrmDriverPanthor
{
    pub fn from(qmd: &DrmDeviceInfo,
        _opts_vec: Option<&Vec<&str>>) -> Result<Rc<RefCell<dyn DrmDriver>>>
    {
        let mut cpath = String::from("/sys/class/drm/");
        let card = Path::new(&qmd.dev_nodes[0].devnode)
            .file_name().unwrap().to_str().unwrap();
        cpath.push_str(card);
        let dev_path = Path::new(&cpath).join("device");

        // Find thermal zone for the GPU
        let mut thermal_zone = None;
        let thermal_path = Path::new("/sys/class/thermal");
        for nr in 0.. {
            let tz_path = thermal_path.join(format!("thermal_zone{}", nr));
            let Ok(tz_type) = fs::read_to_string(tz_path.join("type")) else {
                break;
            };

            if tz_type.trim_end() == "gpu-thermal" {
                thermal_zone = Some(tz_path)
            }
        }

        let pan = DrmDriverPanthor {
            freqs_dir: dev_path.join("devfreq/fb000000.gpu"),
            thermal_zone: thermal_zone,
        };

        Ok(Rc::new(RefCell::new(pan)))
    }
}
