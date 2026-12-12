use crate::{
    gpu::{self, models::*},
    logs::LogStore,
    monitor::Monitor,
    profiles::{Profile, ProfileStore},
    window::{Event, Window, TBM_GETPOS},
};
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn percent(value: f64, total: f64) -> Option<u32> {
    (total > 0. && total.is_finite() && value.is_finite() && value >= 0.)
        .then(|| (100. * value / total).round().min(100.) as u32)
}

const PAGE_SIZE: usize = 200;
type Tuning = (GpuCapabilities, GpuTelemetry);
enum Query {
    Sample(u64),
    Capabilities(u64),
}

enum Reply {
    Devices(Result<Vec<GPUInfo>, String>),
    Sample(String, u64, Result<GpuTelemetry, String>),
    Capabilities(String, u64, Box<Result<Tuning, String>>),
    Write(String, String),
    Notice(String),
}

// Wake the GUI when a worker finishes instead of waiting for the next one-second timer.
#[derive(Clone)]
struct Replies {
    tx: mpsc::Sender<Reply>,
    thread: u32,
}
impl Replies {
    fn send(&self, reply: Reply) -> Result<(), mpsc::SendError<Reply>> {
        self.tx.send(reply)?;
        // Only the wake-up is posted. The channel owns all data, even during modal dialogs.
        unsafe {
            PostThreadMessageW(self.thread, WM_NULL, 0, 0);
        }
        Ok(())
    }
}

pub fn run() -> Result<(), String> {
    let mut app = Desktop::new()?;
    let send = app.tx.clone();
    std::thread::spawn(move || {
        let _ = send.send(Reply::Devices(gpu::get_gpu_list()));
    });
    app.window.open();
    while app.window.pump()? {
        while let Ok(reply) = app.rx.try_recv() {
            app.reply(reply);
        }
        while let Some(event) = app.window.event() {
            if let Err(e) = app.event(event) {
                app.notice(&e);
            }
        }
    }
    Ok(())
}

struct Desktop {
    window: Window,
    tx: Replies,
    rx: mpsc::Receiver<Reply>,
    logs: Arc<LogStore>,
    profiles: ProfileStore,
    profile_list: Vec<Profile>,
    monitors: Vec<Monitor>,
    readers: Vec<mpsc::Sender<Query>>,
    gpus: Vec<GPUInfo>,
    selected: usize,
    generation: u64,
    page: usize,
    samples: HashSet<String>,
    probes: HashSet<String>,
    writes: HashSet<String>,
    rebind_draft: bool,
    limits: Option<Ranges>,
    threshold: Arc<AtomicU32>,
    offset: usize,
    last_sample: Option<Instant>,
    last_read_error: Option<String>,
}
impl Desktop {
    fn new() -> Result<Self, String> {
        let window = Window::new()?;
        window.show(0);
        window.set(400, "85");
        window.range(403, 60, 95);
        window.position(403, 85);
        let (tx, rx) = mpsc::channel();
        let app = Self {
            window,
            tx: Replies {
                tx,
                thread: unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() },
            },
            rx,
            logs: Arc::new(LogStore::new()),
            profiles: ProfileStore::new(),
            profile_list: Vec::new(),
            monitors: Vec::new(),
            readers: Vec::new(),
            gpus: Vec::new(),
            selected: 0,
            generation: 0,
            page: 0,
            samples: HashSet::new(),
            probes: HashSet::new(),
            writes: HashSet::new(),
            limits: None,
            rebind_draft: false,
            threshold: Arc::new(AtomicU32::new(85)),
            offset: 0,
            last_sample: None,
            last_read_error: None,
        };
        app.threshold_label();
        app.tiles(None);
        app.buttons();
        Ok(app)
    }
    fn gpu(&self) -> Result<&GPUInfo, String> {
        self.gpus
            .get(self.selected)
            .ok_or_else(|| "Select an available GPU.".into())
    }
    fn notice(&self, s: &str) {
        self.window.set(11, s);
    }
    fn threshold_label(&self) {
        let limit = self.threshold.load(Ordering::Acquire);
        self.window.set(13, &format!("Threshold   {limit} °C"));
    }
    fn buttons(&self) {
        let current = self.gpu().ok().map(|g| g.uuid.as_str());
        let available = current.is_some();
        let idle = current.is_some_and(|uuid| !self.writes.contains(uuid));
        let mut count = 0;
        self.window.enable(10, available);
        for i in 0..5 {
            let supported = idle && self.limits.as_ref().and_then(|r| r[i]).is_some();
            let id = 200 + i as i32;
            let checked = supported && self.window.checked(id);
            self.window.enable(id, supported);
            self.window.enable(id + 10, checked);
            self.window.enable(id + 20, checked);
            count += usize::from(checked);
        }
        self.window.enable(240, count > 0);
        self.window.set(244, &format!("{count} of 5 selected"));
        self.window.enable(241, idle);
        self.window.enable(402, available);
        self.window.enable(304, available);
        let p = self.chosen_profile();
        self.window.enable(301, p.is_some());
        self.window.enable(302, p.is_some());
        let bound = available && p.and_then(|p| p.gpu_uuid.as_deref()) == current;
        self.window.enable(305, idle && bound);
        self.window.set(
            309,
            match p {
                None if self.profile_list.is_empty() => "Create your first profile in the editor.",
                None => "Select a profile to load or apply it.",
                Some(_) if !bound => "Load the profile to review its GPU binding before applying.",
                Some(_) => "Apply uses the saved values. Save any edits first.",
            },
        );
    }
    fn start_monitors(&mut self) {
        for gpu in &self.gpus {
            let uuid = gpu.uuid.clone();
            let target = gpu.uuid.clone();
            let tx = self.tx.clone();
            let logs = self.logs.clone();
            let index = gpu.index;
            let mut temperatures = gpu::Reader::default();
            let monitor = Monitor::start(
                self.threshold.clone(),
                move || temperatures.temperature(&uuid),
                move || gpu::restore_defaults(&target, true),
                move |success, message| {
                    let s = format!("GPU {index}: {message}");
                    logs.log("thermal_check", success, &s);
                    let _ = tx.send(Reply::Notice(s));
                },
            );
            self.monitors.push(monitor);
            let (request, jobs) = mpsc::channel();
            let uuid = gpu.uuid.clone();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let mut reader = gpu::Reader::default();
                for query in jobs {
                    let reply = match query {
                        Query::Sample(generation) => {
                            Reply::Sample(uuid.clone(), generation, reader.telemetry(&uuid))
                        }
                        Query::Capabilities(generation) => Reply::Capabilities(
                            uuid.clone(),
                            generation,
                            Box::new(reader.tuning(&uuid)),
                        ),
                    };
                    if tx.send(reply).is_err() {
                        break;
                    }
                }
            });
            self.readers.push(request);
        }
    }
    fn select(&mut self, index: usize) {
        self.selected = index;
        self.generation += 1;
        self.limits = None;
        self.last_read_error = None;
        self.clear_sample();
        self.window.set(
            1000,
            if self.gpus.is_empty() {
                "No NVIDIA GPUs detected."
            } else {
                "Reading telemetry..."
            },
        );
        self.window.set(
            242,
            if self.gpus.is_empty() {
                "No GPU available."
            } else {
                "Reading GPU capabilities..."
            },
        );
        for i in 0..5 {
            self.window.send(200 + i, BM_SETCHECK, 0, 0);
            self.window.set(220 + i, "");
            self.window.set(230 + i, "");
        }
        self.buttons();
        self.poll_view();
    }
    fn poll_view(&mut self) {
        let Ok(gpu) = self.gpu() else { return };
        let uuid = gpu.uuid.clone();
        let generation = self.generation;
        let query = if self.page == 0 && self.samples.insert(uuid.clone()) {
            Query::Sample(generation)
        } else if self.page == 1 && self.limits.is_none() && self.probes.insert(uuid) {
            Query::Capabilities(generation)
        } else {
            return;
        };
        if self.readers[self.selected].send(query).is_err() {
            self.notice("GPU read worker stopped.");
        }
    }
    fn clear_sample(&mut self) {
        self.last_sample = None;
        self.window.chart(None);
        self.window.set(1003, "");
        self.tiles(None);
    }

    // Do not join readings across a long pause or leave a frozen chart marked live.
    fn expire_sample(&mut self) {
        if self
            .last_sample
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(3))
        {
            self.clear_sample();
            self.window.set(1000, "Waiting for telemetry...");
        }
    }

    fn tiles(&self, t: Option<&GpuTelemetry>) {
        let limit = self.threshold.load(Ordering::Acquire);
        let labels = [
            "Temperature",
            "GPU usage",
            "Power draw",
            "VRAM used",
            "Core clock",
            "Memory clock",
            "Power limit",
            "Memory controller",
        ];
        let readings = t.map(|t| {
            [
                (
                    format!("{} °C", t.temperature_c),
                    percent(t.temperature_c.into(), limit.into()),
                ),
                (
                    format!("{}%", t.gpu_utilization_percent),
                    Some(t.gpu_utilization_percent.min(100)),
                ),
                (
                    t.power_draw_watts
                        .map_or_else(|| "N/A".into(), |w| format!("{w:.1} W")),
                    t.power_draw_watts
                        .zip(t.power_limit_watts)
                        .and_then(|(draw, limit)| percent(draw, limit)),
                ),
                (
                    format!(
                        "{:.1} / {:.1} GiB",
                        t.memory_used_mb as f64 / 1024.,
                        t.memory_total_mb as f64 / 1024.
                    ),
                    percent(t.memory_used_mb as f64, t.memory_total_mb as f64),
                ),
                (format!("{} MHz", t.core_clock_mhz), None),
                (format!("{} MHz", t.memory_clock_mhz), None),
                (
                    t.power_limit_watts
                        .map_or_else(|| "N/A".into(), |w| format!("{w:.0} W")),
                    None,
                ),
                (format!("{}%", t.memory_utilization_percent), None),
            ]
        });
        for (i, label) in labels.iter().enumerate() {
            let (value, meter) = readings
                .as_ref()
                .map_or(("—", None), |items| (items[i].0.as_str(), items[i].1));
            self.window
                .tile(1010 + i as i32, &format!("{label}\n{value}"), meter);
        }
    }
    fn read_error(&mut self, error: String) {
        if self.last_read_error.as_deref() != Some(&error) {
            self.logs.log("read_gpu", false, &error);
            self.notice(&error);
            self.last_read_error = Some(error);
        }
    }
    fn reply(&mut self, reply: Reply) {
        match reply {
            Reply::Devices(Ok(gpus)) => {
                self.gpus = gpus;
                for gpu in &self.gpus {
                    self.window
                        .add(10, &format!("GPU {}  -  {}", gpu.index, gpu.name));
                }
                self.window.send(10, CB_SETCURSEL, 0, 0);
                self.start_monitors();
                self.select(0);
                self.notice(match self.gpus.len() {
                    0 => "No NVIDIA GPU found. Check the driver and restart GPU Tuner.",
                    1 => "Thermal protection is monitoring 1 GPU.",
                    _ => "Thermal protection is monitoring all detected GPUs.",
                });
            }
            Reply::Devices(Err(e)) => {
                self.window.set(1000, "GPU detection failed.");
                self.window.set(
                    242,
                    "GPU detection failed. Check the NVIDIA driver and restart GPU Tuner.",
                );
                self.read_error(e);
            }
            Reply::Notice(s) => self.notice(&s),
            Reply::Sample(uuid, generation, result) => {
                self.samples.remove(&uuid);
                if self.generation != generation || self.page != 0 {
                    return;
                }
                match result {
                    Ok(t) => {
                        self.expire_sample();
                        let Ok(g) = self.gpu() else { return };
                        if self.last_sample.is_none() {
                            self.window.set(1000, "Live telemetry");
                            self.window.set(
                                1003,
                                &format!("Driver {}     •     1 s refresh", g.driver_version),
                            );
                        }
                        self.last_sample = Some(Instant::now());
                        if self
                            .last_read_error
                            .as_deref()
                            .is_some_and(|s| self.window.text(11) == s)
                        {
                            self.notice("Telemetry restored.");
                        }
                        self.tiles(Some(&t));
                        self.window
                            .chart(Some((t.temperature_c, t.gpu_utilization_percent)));
                        self.last_read_error = None;
                    }
                    Err(e) => {
                        self.window.set(1000, "Telemetry unavailable.");
                        self.clear_sample();
                        self.read_error(e);
                    }
                }
            }
            Reply::Capabilities(uuid, generation, result) => {
                self.probes.remove(&uuid);
                if self.generation != generation {
                    return;
                }
                match *result {
                    Ok((caps, t)) => {
                        let ranges = caps.ranges;
                        let values = [
                            t.power_limit_watts.map(f64::round),
                            Some(t.core_clock_mhz.into()),
                            Some(t.memory_clock_mhz.into()),
                            Some(0.),
                            Some(0.),
                        ];
                        for (i, r) in ranges.iter().enumerate() {
                            let id = i as i32;
                            if let Some((lo, hi)) = r {
                                self.window.set(230 + id, &format!("{lo} to {hi}"));
                                self.window
                                    .range(210 + id, lo.ceil() as i32, hi.floor() as i32);
                                if let Some(value) = values[i] {
                                    let value = value.clamp(*lo, *hi);
                                    self.window.set(220 + id, &value.to_string());
                                    self.window.position(210 + id, value as i32);
                                } else {
                                    self.window.set(220 + id, "");
                                    self.window.position(210 + id, lo.ceil() as i32);
                                }
                            } else {
                                self.window.set(230 + id, "Unavailable");
                            }
                        }
                        let mut notes = caps.notes;
                        if t.power_limit_watts.is_none() && ranges[0].is_some() {
                            notes.insert(
                                0,
                                "Current power limit unavailable. Enter a target to change it."
                                    .into(),
                            );
                        }
                        self.window.set(242, &notes.join("\r\n"));
                        self.limits = Some(ranges);
                        self.buttons();
                        self.last_read_error = None;
                    }
                    Err(e) => {
                        self.window.set(242, &e);
                        self.read_error(e);
                    }
                }
            }
            Reply::Write(uuid, s) => {
                self.writes.remove(&uuid);
                if self.gpu().is_ok_and(|g| g.uuid == uuid) {
                    self.select(self.selected);
                }
                self.buttons();
                self.notice(&s);
            }
        }
    }
    fn event(&mut self, event: Event) -> Result<(), String> {
        match event {
            Event::Tick => {
                if self.page == 0 {
                    self.expire_sample();
                }
                for i in 0..self.monitors.len() {
                    if self.monitors[i].timed_out() {
                        self.notice(&format!(
                            "GPU {}: driver operation exceeded 5 seconds. Waiting for this GPU.",
                            self.gpus[i].index
                        ));
                    }
                }
                let warnings = self.logs.take_warnings();
                if !warnings.is_empty() {
                    self.notice(&warnings.join("; "));
                }
                self.poll_view();
            }
            Event::Select(10) => {
                let i = self.window.send(10, CB_GETCURSEL, 0, 0) as usize;
                if i < self.gpus.len() && i != self.selected {
                    if !self.rebind_draft {
                        self.window.set(303, "");
                        for field in 310..315 {
                            self.window.set(field, "");
                        }
                    }
                    self.select(i);
                }
            }
            Event::Select(300) => self.buttons(),
            Event::Click(id @ 20..=24) => {
                let next = (id - 20) as usize;
                if self.page == next {
                    return Ok(());
                }
                self.page = next;
                if next == 0 {
                    self.expire_sample();
                }
                self.window.show(self.page);
                match self.page {
                    0 | 1 => self.poll_view(),
                    2 => self.refresh_profiles(None)?,
                    4 => self.show_logs(0)?,
                    _ => {}
                }
                self.buttons();
            }
            Event::Click(200..=204) => self.buttons(),
            Event::Slide(id @ 210..=214) => {
                self.window
                    .set(id + 10, &self.window.send(id, TBM_GETPOS, 0, 0).to_string());
            }
            Event::Commit(id @ 220..=224) => {
                if let Ok(v) = self.window.text(id).parse::<f64>() {
                    self.window.position(id - 10, v.round() as i32);
                }
            }
            Event::Click(240) => self.apply(self.selected_command()?)?,
            Event::Click(241) => {
                let gpu = self.gpu()?.clone();
                if self.window.confirm(&format!(
                    "Restore the default power limit, clocks and offsets on {} ({})?",
                    gpu.name, gpu.uuid
                )) {
                    self.write(gpu.uuid.clone(), "reset_gpu_settings", move || {
                        gpu::restore_defaults(&gpu.uuid, false)
                    });
                }
            }
            Event::Click(301) => self.load_profile()?,
            Event::Click(302) => {
                let name = self
                    .chosen_profile()
                    .ok_or("Select a profile.")?
                    .name
                    .clone();
                if self.window.confirm(&format!("Delete profile {name}?")) {
                    self.profiles.delete(&name)?;
                    self.logs.log("delete_profile", true, &name);
                    self.refresh_profiles(None)?;
                    self.notice("Profile deleted.");
                }
            }
            Event::Click(304) => self.save_profile()?,
            Event::Click(305) => {
                let p = self.chosen_profile().ok_or("Select a saved profile.")?;
                let gpu_uuid = self.gpu()?.uuid.clone();
                if p.gpu_uuid.as_ref() != Some(&gpu_uuid) {
                    return Err("Select the intended GPU, review the profile values and save it again before applying.".into());
                }
                self.apply(TuningCommand {
                    gpu_uuid,
                    settings: p.settings.clone(),
                })?;
            }
            Event::Slide(403) => {
                let v = self.window.send(403, TBM_GETPOS, 0, 0) as u32;
                self.window.set(400, &v.to_string());
            }
            Event::Click(401) => match crate::monitor::threshold(&self.window.text(400)) {
                Ok(v) => {
                    self.threshold.store(v, Ordering::Release);
                    self.window.position(403, v as i32);
                    self.threshold_label();
                    if self.last_sample.is_some() {
                        self.clear_sample();
                        self.window.set(1000, "Reading telemetry...");
                    }
                    self.notice(&format!("Thermal protection threshold set to {v} °C."));
                }
                Err(e) => {
                    let active = self.threshold.load(Ordering::Acquire);
                    self.window.set(400, &active.to_string());
                    self.window.position(403, active as i32);
                    return Err(e);
                }
            },
            Event::Click(402) => {
                if let Some(m) = self.monitors.get(self.selected) {
                    m.check();
                    self.notice("Checking temperature...");
                }
            }
            Event::Click(501) => self.show_logs(0)?,
            Event::Click(502) => self.show_logs(self.offset.saturating_sub(PAGE_SIZE))?,
            Event::Click(503) => self.show_logs(self.offset + PAGE_SIZE)?,
            Event::Click(504) if self.window.confirm("Clear the active and rotated logs?") => {
                self.logs.clear()?;
                self.show_logs(0)?;
                self.notice("Logs cleared.");
            }
            _ => {}
        }
        Ok(())
    }

    fn selected_command(&self) -> Result<TuningCommand, String> {
        let limits = self
            .limits
            .as_ref()
            .ok_or("GPU capabilities are unavailable.")?;
        let mut fields: [String; 5] = Default::default();
        for (i, field) in fields.iter_mut().enumerate() {
            if self.window.checked(200 + i as i32) {
                *field = self.window.text(220 + i as i32);
                if field.trim().is_empty() {
                    return Err(format!("Enter a value for {}.", LABELS[i]));
                }
            }
        }
        let settings = Settings::parse(&fields)?;
        settings.validate(limits)?;
        Ok(TuningCommand {
            gpu_uuid: self.gpu()?.uuid.clone(),
            settings,
        })
    }
    fn write(
        &mut self,
        uuid: String,
        action: &'static str,
        op: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if !self.writes.insert(uuid.clone()) {
            return;
        }
        self.buttons();
        self.notice("Waiting for the NVIDIA driver...");
        let logs = self.logs.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let (ok, text) = match op() {
                Ok(text) => (true, text),
                Err(text) => (false, text),
            };
            logs.log(action, ok, &text);
            let _ = tx.send(Reply::Write(uuid.clone(), format!("{uuid}: {text}")));
        });
    }
    fn apply(&mut self, cmd: TuningCommand) -> Result<(), String> {
        let summary: Vec<_> = LABELS
            .iter()
            .zip(cmd.settings.fields())
            .filter(|(_, value)| !value.is_empty())
            .map(|(label, value)| {
                let unit = if label == &LABELS[0] { "W" } else { "MHz" };
                format!("{label}: {value} {unit}")
            })
            .collect();
        if summary.is_empty() {
            return Err("Select at least one tuning value.".into());
        }
        if self.window.confirm(&format!(
            "Apply to {} ({})?\n\n{}",
            self.gpu()?.name,
            cmd.gpu_uuid,
            summary.join("\n")
        )) {
            self.write(cmd.gpu_uuid.clone(), "apply_tuning", move || {
                gpu::apply_tuning(cmd)
            });
        }
        Ok(())
    }
    fn chosen_profile(&self) -> Option<&Profile> {
        self.profile_list
            .get(self.window.send(300, LB_GETCURSEL, 0, 0) as usize)
    }
    fn refresh_profiles(&mut self, select: Option<&str>) -> Result<(), String> {
        let list = self.profiles.list()?;
        self.window.send(300, LB_RESETCONTENT, 0, 0);
        for (i, p) in list.iter().enumerate() {
            self.window.add(300, &p.name);
            if select == Some(&p.name) {
                self.window.send(300, LB_SETCURSEL, i, 0);
            }
        }
        self.profile_list = list;
        self.buttons();
        Ok(())
    }
    fn load_profile(&mut self) -> Result<(), String> {
        let profile = self
            .chosen_profile()
            .ok_or("Select a saved profile.")?
            .clone();
        let target = self
            .gpus
            .iter()
            .position(|g| Some(&g.uuid) == profile.gpu_uuid.as_ref());
        self.rebind_draft = target.is_none();
        if let Some(i) = target {
            self.window.send(10, CB_SETCURSEL, i, 0);
            self.select(i);
        }
        self.window.set(303, &profile.name);
        for (i, s) in profile.settings.fields().iter().enumerate() {
            self.window.set(310 + i as i32, s);
        }
        self.notice(if target.is_some() {
            "Profile loaded. Review its values before applying."
        } else {
            "Select the intended GPU, review values and save to rebind this profile."
        });
        Ok(())
    }
    fn save_profile(&mut self) -> Result<(), String> {
        let name = self.window.text(303).trim().to_owned();
        if name.is_empty() {
            return Err("Enter a profile name.".into());
        }
        let gpu = self.gpu()?;
        let settings = Settings::parse(&std::array::from_fn(|i| self.window.text(310 + i as i32)))?;
        self.profiles.save(Profile {
            name: name.clone(),
            gpu_index: gpu.index,
            gpu_uuid: Some(gpu.uuid.clone()),
            settings,
            created_at: String::new(),
            updated_at: String::new(),
        })?;
        self.logs.log("save_profile", true, &name);
        self.rebind_draft = false;
        self.refresh_profiles(Some(&name))?;
        self.notice("Profile saved.");
        Ok(())
    }
    fn show_logs(&mut self, offset: usize) -> Result<(), String> {
        let entries = self.logs.read(offset, PAGE_SIZE)?;
        if offset > 0 && entries.is_empty() {
            self.window.enable(503, false);
            return Ok(());
        }
        self.offset = offset;
        let lines: Vec<_> = entries
            .iter()
            .map(|e| {
                format!(
                    "{}  {:<4}  {:<18}  {}",
                    crate::platform::local_time(&e.timestamp),
                    if e.success { "OK" } else { "FAIL" },
                    e.action,
                    e.message
                )
            })
            .collect();
        self.window.set(
            500,
            if lines.is_empty() {
                "No log entries.".into()
            } else {
                lines.join("\r\n")
            }
            .as_str(),
        );
        let noun = if entries.len() == 1 {
            "entry"
        } else {
            "entries"
        };
        self.window.set(
            506,
            &format!(
                "Page {}     •     {} {noun}",
                offset / PAGE_SIZE + 1,
                entries.len()
            ),
        );
        self.window.enable(502, offset > 0);
        self.window.enable(503, entries.len() == PAGE_SIZE);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_controls_bind_only_checked_values_and_reject_stale_gpu_replies() {
        let mut app = Desktop::new().unwrap();
        let mut receivers = Vec::new();
        for (index, uuid) in ["gpu-a", "gpu-b"].into_iter().enumerate() {
            app.gpus.push(GPUInfo {
                index: index as u32,
                uuid: uuid.into(),
                name: uuid.into(),
                driver_version: String::new(),
            });
            let (tx, rx) = mpsc::channel();
            app.readers.push(tx);
            receivers.push(rx);
            app.window.add(10, uuid);
        }
        app.page = 1;
        app.select(0);
        let Query::Capabilities(old) = receivers[0].recv().unwrap() else {
            panic!("expected capability probe")
        };
        app.limits = Some([Some((20., 300.)), None, None, Some((-150., 300.)), None]);
        app.buttons();
        app.window.send(203, BM_CLICK, 0, 0);
        while let Some(event) = app.window.event() {
            app.event(event).unwrap();
        }
        app.window.set(223, "-140");
        let c = app.selected_command().unwrap();
        assert_eq!(c.gpu_uuid, "gpu-a");
        assert_eq!(c.settings.power_limit_watts, None);
        assert_eq!(c.settings.core_clock_offset_mhz, Some(-140));
        app.window.set(223, "-151");
        assert!(app.selected_command().is_err());
        app.window.send(10, CB_SETCURSEL, 1, 0);
        app.event(Event::Select(10)).unwrap();
        assert!(!app.window.checked(203));
        assert!(app.selected_command().is_err());
        app.reply(Reply::Capabilities(
            "gpu-a".into(),
            old,
            Box::new(Err("stale response".into())),
        ));
        assert_ne!(app.window.text(242), "stale response");
        app.page = 0;
        app.reply(Reply::Sample("gpu-a".into(), old, Err("old sample".into())));
        assert_eq!(app.window.text(1000), "Reading telemetry...");
        app.window.position(403, 65);
        app.event(Event::Slide(403)).unwrap();
        assert_eq!(app.window.text(400), "65");
        assert_eq!(app.threshold.load(Ordering::Acquire), 85);
        assert!(app.window.text(13).contains("85 °C"));
        app.window.set(400, "100");
        assert!(app.event(Event::Click(401)).is_err());
        assert_eq!(app.window.text(400), "85");
        assert_eq!(app.window.slide_value(403), 85);
        app.window.set(400, "92");
        app.event(Event::Click(401)).unwrap();
        assert_eq!(app.threshold.load(Ordering::Acquire), 92);
        assert!(app.window.text(13).contains("92 °C"));
    }

    #[test]
    fn meter_limits_and_missing_values() {
        assert_eq!(percent(54., 85.), Some(64));
        assert_eq!(percent(0., 300.), Some(0));
        assert_eq!(percent(330., 300.), Some(100));
        assert_eq!(percent(1., 0.), None);
        assert_eq!(percent(f64::NAN, 100.), None);
    }

    #[test]
    fn missing_power_is_not_zero_and_stalled_telemetry_expires() {
        let mut app = Desktop::new().unwrap();
        app.gpus.push(GPUInfo {
            index: 0,
            uuid: "demo".into(),
            name: "demo".into(),
            driver_version: "600".into(),
        });
        let mut sample = GpuTelemetry {
            temperature_c: 54,
            gpu_utilization_percent: 72,
            memory_utilization_percent: 35,
            core_clock_mhz: 2655,
            memory_clock_mhz: 14001,
            power_draw_watts: None,
            power_limit_watts: None,
            memory_used_mb: 11264,
            memory_total_mb: 16384,
        };
        app.reply(Reply::Sample("demo".into(), 0, Ok(sample.clone())));
        assert!(app.window.text(1012).ends_with("N/A"));
        assert!(app.window.text(1016).ends_with("N/A"));
        assert!(app.window.text(1013).ends_with("11.0 / 16.0 GiB"));
        sample.power_draw_watts = Some(0.);
        app.reply(Reply::Sample("demo".into(), 0, Ok(sample.clone())));
        assert!(app.window.text(1012).ends_with("0.0 W"));
        app.last_sample = Some(Instant::now() - Duration::from_secs(4));
        app.expire_sample();
        assert!(app.window.text(1010).ends_with("—"));
        assert_eq!(app.window.text(1003), "");
        assert!(app.window.text(1000).starts_with("Waiting"));
        let caps = GpuCapabilities {
            ranges: [Some((120., 300.)), None, None, None, None],
            notes: vec![],
        };
        app.reply(Reply::Capabilities(
            "demo".into(),
            0,
            Box::new(Ok((caps, sample))),
        ));
        assert_eq!(app.window.text(220), "");
        app.window.send(200, BM_SETCHECK, 1, 0);
        assert!(app.selected_command().is_err());
    }

    #[test]
    fn worker_replies_wake_the_ui() {
        let app = Desktop::new().unwrap();
        let sender = app.tx.clone();
        std::thread::spawn(move || sender.send(Reply::Notice("ready".into())).unwrap())
            .join()
            .unwrap();
        let mut msg = MSG::default();
        // HWND(-1) restricts PeekMessage to thread messages.
        let found = unsafe {
            PeekMessageW(
                &mut msg,
                std::ptr::without_provenance_mut(usize::MAX),
                WM_NULL,
                WM_NULL,
                PM_REMOVE,
            )
        };
        assert_ne!(found, 0);
        assert_eq!(msg.message, WM_NULL);
        assert!(matches!(app.rx.try_recv(),Ok(Reply::Notice(s)) if s=="ready"));
    }
}
