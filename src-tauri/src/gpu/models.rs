use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct GPUInfo {
    pub index: u32,
    pub uuid: String,
    pub name: String,
    pub driver_version: String,
}

#[derive(Debug, Clone)]
pub struct GpuTelemetry {
    pub temperature_c: u32,
    pub gpu_utilization_percent: u32,
    pub memory_utilization_percent: u32,
    pub core_clock_mhz: u32,
    pub memory_clock_mhz: u32,
    pub power_draw_watts: Option<f64>,
    pub power_limit_watts: Option<f64>,
    pub memory_used_mb: u64,
    pub memory_total_mb: u64,
}

/// Display names of the tunable settings, in the order of `Settings::values` and `Ranges`.
pub const LABELS: [&str; 5] = [
    "Power limit",
    "Core clock",
    "Memory clock",
    "Core offset",
    "Memory offset",
];

/// Writable range of each setting, or `None` when the GPU or driver cannot set it.
pub type Ranges = [Option<(f64, f64)>; 5];

#[derive(Debug, Clone)]
pub struct GpuCapabilities {
    pub ranges: Ranges,
    pub notes: Vec<String>,
}

/// Requested settings. `None` leaves a setting untouched; a zero offset is an explicit value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub power_limit_watts: Option<f64>,
    pub core_clock_mhz: Option<u32>,
    pub memory_clock_mhz: Option<u32>,
    pub core_clock_offset_mhz: Option<i32>,
    pub memory_clock_offset_mhz: Option<i32>,
}

impl Settings {
    /// Parse the five text fields; blank fields are skipped.
    pub fn parse(fields: &[String; 5]) -> Result<Self, String> {
        fn parse<T: std::str::FromStr>(s: &str, label: &str) -> Result<Option<T>, String> {
            let s = s.trim();
            if s.is_empty() {
                return Ok(None);
            }
            s.parse()
                .map(Some)
                .map_err(|_| format!("Invalid number for {label}."))
        }
        let settings = Self {
            power_limit_watts: parse(&fields[0], LABELS[0])?,
            core_clock_mhz: parse(&fields[1], LABELS[1])?,
            memory_clock_mhz: parse(&fields[2], LABELS[2])?,
            core_clock_offset_mhz: parse(&fields[3], LABELS[3])?,
            memory_clock_offset_mhz: parse(&fields[4], LABELS[4])?,
        };
        if settings
            .power_limit_watts
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            return Err("Power limit must be positive and finite.".into());
        }
        Ok(settings)
    }

    pub fn values(&self) -> [Option<f64>; 5] {
        [
            self.power_limit_watts,
            self.core_clock_mhz.map(f64::from),
            self.memory_clock_mhz.map(f64::from),
            self.core_clock_offset_mhz.map(f64::from),
            self.memory_clock_offset_mhz.map(f64::from),
        ]
    }

    /// The text-field form of `values`; blank for unset settings.
    pub fn fields(&self) -> [String; 5] {
        self.values()
            .map(|v| v.map(|v| v.to_string()).unwrap_or_default())
    }

    pub fn validate(&self, ranges: &Ranges) -> Result<(), String> {
        let values = self.values();
        if values.iter().all(Option::is_none) {
            return Err("Select at least one tuning value.".into());
        }
        for ((value, range), label) in values.into_iter().zip(ranges).zip(LABELS) {
            let Some(value) = value else { continue };
            let (lo, hi) = range.ok_or_else(|| format!("{label} is unavailable on this GPU."))?;
            if !(lo..=hi).contains(&value) {
                return Err(format!("{label} {value} is outside {lo} to {hi}."));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct TuningCommand {
    pub gpu_uuid: String,
    pub settings: Settings,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_fields_and_validates_ranges() {
        let mut fields = <[String; 5]>::default();
        fields[3] = "0".into();
        let s = Settings::parse(&fields).unwrap();
        assert_eq!(s.core_clock_offset_mhz, Some(0));
        assert_eq!(s.memory_clock_offset_mhz, None);
        assert_eq!(s.fields(), fields);
        fields[1] = "1.5".into();
        assert!(Settings::parse(&fields).is_err());
        fields[1].clear();
        fields[0] = "NaN".into();
        assert!(Settings::parse(&fields).is_err());

        let ranges = [Some((20., 300.)), None, None, Some((-150., 300.)), None];
        assert!(Settings::default().validate(&ranges).is_err());
        assert!(s.validate(&ranges).is_ok());
        let low = Settings {
            core_clock_offset_mhz: Some(-151),
            ..s.clone()
        };
        assert!(low.validate(&ranges).is_err());
        let unsupported = Settings {
            core_clock_mhz: Some(1500),
            ..s
        };
        assert!(unsupported.validate(&ranges).is_err());
    }
}
