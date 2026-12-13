// SPDX-License-Identifier: GPL-3.0-only
//! Bambuddy's REST API (BambuddyClient.kt, BambuddyModels.kt, PrinterInfoApi.kt): everything under
//! /api/v1, the API key in the X-API-Key header. Models read leniently: every field has a default, so a
//! field Bambuddy drops or renames never breaks parsing.
// The models keep the fields Bambuddy sends that the screens don't show (yet).
#![allow(dead_code)]

use serde_json::{Value, json};

use super::{Api, ApiError, J, JD};

fn q(pairs: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    pairs.to_vec()
}

fn list<T>(v: &Value, f: impl Fn(&Value) -> T) -> Vec<T> {
    v.items().iter().map(f).collect()
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.a(key).iter().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

fn ints(v: &Value, key: &str) -> Vec<i64> {
    v.a(key).iter().filter_map(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64))).collect()
}

// ---------------------------------------------------------------- printers

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Printer {
    pub id: i64,
    pub name: String,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub location: Option<String>,
    pub is_active: bool,
    pub nozzle_count: i64,
    pub camera_rotation: i64,
}

impl Printer {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            name: v.sd("name"),
            model: v.s("model"),
            serial_number: v.s("serial_number"),
            location: v.s("location"),
            is_active: v.bd("is_active", true),
            nozzle_count: v.id("nozzle_count", 1),
            camera_rotation: v.id("camera_rotation", 0),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HmsError {
    pub code: String,
    pub module: i64,
    /// 1 error (print stopped), 2 warning (paused), 3 notice.
    pub severity: i64,
    pub full_code: String,
    /// Bambu's own sentence for the code (English).
    pub description: Option<String>,
}

impl HmsError {
    fn from(v: &Value) -> Self {
        Self { code: v.sd("code"), module: v.id("module", 0), severity: v.id("severity", 0), full_code: v.sd("full_code"), description: v.s("description") }
    }
    /// The code to show and to tell errors apart by.
    pub fn key(&self) -> Option<String> {
        let c = if self.full_code.is_empty() { &self.code } else { &self.full_code };
        if c.is_empty() { None } else { Some(c.to_uppercase()) }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AmsTray {
    pub id: i64,
    /// RRGGBBAA.
    pub tray_color: Option<String>,
    pub tray_type: Option<String>,
    pub tray_sub_brands: Option<String>,
    /// Percent left as reported by the AMS; -1 or 0 when unknown.
    pub remain: i64,
    pub tag_uid: Option<String>,
    pub tray_uuid: Option<String>,
    /// 9 = empty, 10 = spool present but not loaded, 11 = loaded.
    pub state: Option<i64>,
    pub exists: Option<bool>,
}

impl AmsTray {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            tray_color: v.s("tray_color"),
            tray_type: v.s("tray_type"),
            tray_sub_brands: v.s("tray_sub_brands"),
            remain: v.id("remain", -1),
            tag_uid: v.s("tag_uid"),
            tray_uuid: v.s("tray_uuid"),
            state: v.i("state"),
            exists: v.b("exists"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AmsUnit {
    pub id: i64,
    pub humidity: Option<i64>,
    pub temp: Option<f64>,
    pub is_ams_ht: bool,
    pub tray: Vec<AmsTray>,
    /// Minutes of drying left.
    pub dry_time: i64,
    /// "ams", "n3f" (AMS 2 Pro), "n3s" (AMS HT) or "".
    pub module_type: String,
    /// 0 off, 1 checking, 2 drying, 3 cooling, 4 stopping, 5 error, 6 heater out of control.
    pub dry_status: i64,
    /// 0 off, 1 heating, 2 dehumidifying.
    pub dry_sub_status: i64,
    pub dry_sf_reason: Vec<i64>,
    pub dry_target_temp: Option<i64>,
    pub dry_filament: Option<String>,
    pub dry_countdown_stalled: bool,
}

impl AmsUnit {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            humidity: v.i("humidity"),
            temp: v.f("temp"),
            is_ams_ht: v.bd("is_ams_ht", false),
            tray: list(&v["tray"], AmsTray::from),
            dry_time: v.id("dry_time", 0),
            module_type: v.sd("module_type"),
            dry_status: v.id("dry_status", 0),
            dry_sub_status: v.id("dry_sub_status", 0),
            dry_sf_reason: ints(v, "dry_sf_reason"),
            dry_target_temp: v.i("dry_target_temp"),
            dry_filament: v.s("dry_filament"),
            dry_countdown_stalled: v.bd("dry_countdown_stalled", false),
        }
    }
    /// Only the AMS 2 Pro and the AMS HT have a heater.
    pub fn can_dry(&self) -> bool {
        self.module_type == "n3f" || self.module_type == "n3s"
    }
    /// 85° on an AMS HT, 65° on an AMS 2 Pro.
    pub fn max_dry_temp(&self) -> i64 {
        if self.module_type == "n3s" { 85 } else { 65 }
    }
    pub fn drying(&self) -> bool {
        self.dry_time > 0 || (1..=3).contains(&self.dry_status)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Offline,
    Idle,
    Preparing,
    Printing,
    Paused,
    Finished,
    Failed,
    Unknown,
}

impl Phase {
    pub fn of(connected: bool, state: Option<&str>) -> Phase {
        if !connected {
            return Phase::Offline;
        }
        match state.map(|s| s.to_uppercase()).as_deref() {
            Some("IDLE") => Phase::Idle,
            Some("PREPARE") | Some("SLICING") => Phase::Preparing,
            Some("RUNNING") => Phase::Printing,
            Some("PAUSE") => Phase::Paused,
            Some("FINISH") => Phase::Finished,
            Some("FAILED") => Phase::Failed,
            _ => Phase::Unknown,
        }
    }
    pub fn is_active(self) -> bool {
        matches!(self, Phase::Preparing | Phase::Printing | Phase::Paused)
    }
    pub fn name(self) -> &'static str {
        match self {
            Phase::Offline => "OFFLINE",
            Phase::Idle => "IDLE",
            Phase::Preparing => "PREPARING",
            Phase::Printing => "PRINTING",
            Phase::Paused => "PAUSED",
            Phase::Finished => "FINISHED",
            Phase::Failed => "FAILED",
            Phase::Unknown => "UNKNOWN",
        }
    }
    pub fn from_name(s: &str) -> Option<Phase> {
        [Phase::Offline, Phase::Idle, Phase::Preparing, Phase::Printing, Phase::Paused, Phase::Finished, Phase::Failed, Phase::Unknown].into_iter().find(|p| p.name() == s)
    }
}

/// Live state of one printer, from GET /printers/{id}/status or a WebSocket "printer_status" message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrinterStatus {
    pub id: i64,
    pub name: String,
    pub connected: bool,
    pub state: Option<String>,
    pub current_print: Option<String>,
    pub subtask_name: Option<String>,
    pub progress: Option<f64>,
    /// Minutes.
    pub remaining_time: Option<i64>,
    pub layer_num: Option<i64>,
    pub total_layers: Option<i64>,
    pub temperatures: Value,
    pub cover_url: Option<String>,
    pub hms_errors: Vec<HmsError>,
    pub ams: Option<Vec<AmsUnit>>,
    pub vt_tray: Vec<AmsTray>,
    /// Global tray id loaded now: ams * 4 + slot, 254 = external spool, 255 = none.
    pub tray_now: i64,
    /// 1 silent, 2 standard, 3 sport, 4 ludicrous.
    pub speed_level: i64,
    pub chamber_light: bool,
    pub cooling_fan_speed: Option<i64>,
    pub big_fan1_speed: Option<i64>,
    pub big_fan2_speed: Option<i64>,
    pub awaiting_plate_clear: bool,
    pub expected_tray: Option<i64>,
    pub supports_drying: bool,
    pub supports_drying_while_printing: bool,
    pub drying_screen_only: bool,
    pub current_archive_id: Option<i64>,
    pub current_plate_id: Option<i64>,
    pub stg_cur_name: Option<String>,
    pub wifi_signal: Option<i64>,
    pub firmware_version: Option<String>,
}

impl PrinterStatus {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            name: v.sd("name"),
            connected: v.bd("connected", false),
            state: v.s("state"),
            current_print: v.s("current_print"),
            subtask_name: v.s("subtask_name"),
            progress: v.f("progress"),
            remaining_time: v.i("remaining_time"),
            layer_num: v.i("layer_num"),
            total_layers: v.i("total_layers"),
            temperatures: v.o("temperatures").clone(),
            cover_url: v.s("cover_url"),
            hms_errors: list(&v["hms_errors"], HmsError::from),
            ams: v.get("ams").filter(|a| a.is_array()).map(|a| list(a, AmsUnit::from)),
            vt_tray: list(&v["vt_tray"], AmsTray::from),
            tray_now: v.id("tray_now", 255),
            speed_level: v.id("speed_level", 2),
            chamber_light: v.bd("chamber_light", false),
            cooling_fan_speed: v.i("cooling_fan_speed"),
            big_fan1_speed: v.i("big_fan1_speed"),
            big_fan2_speed: v.i("big_fan2_speed"),
            awaiting_plate_clear: v.bd("awaiting_plate_clear", false),
            expected_tray: v.i("expected_tray"),
            supports_drying: v.bd("supports_drying", false),
            supports_drying_while_printing: v.bd("supports_drying_while_printing", false),
            drying_screen_only: v.bd("drying_screen_only", false),
            current_archive_id: v.i("current_archive_id"),
            current_plate_id: v.i("current_plate_id"),
            stg_cur_name: v.s("stg_cur_name"),
            wifi_signal: v.i("wifi_signal"),
            firmware_version: v.s("firmware_version"),
        }
    }
    pub fn temp(&self, key: &str) -> Option<f64> {
        self.temperatures.f(key)
    }
    pub fn nozzle(&self) -> Option<f64> {
        self.temp("nozzle")
    }
    pub fn nozzle_target(&self) -> Option<f64> {
        self.temp("nozzle_target")
    }
    pub fn bed(&self) -> Option<f64> {
        self.temp("bed")
    }
    pub fn bed_target(&self) -> Option<f64> {
        self.temp("bed_target")
    }
    pub fn chamber(&self) -> Option<f64> {
        self.temp("chamber")
    }
    pub fn job_name(&self) -> Option<String> {
        self.subtask_name.clone().filter(|s| !s.trim().is_empty()).or_else(|| self.current_print.clone().filter(|s| !s.trim().is_empty()))
    }
    pub fn phase(&self) -> Phase {
        Phase::of(self.connected, self.state.as_deref())
    }
    /// Fills in what a WebSocket update leaves out from the previous full status.
    pub fn merge(mut self, previous: Option<&PrinterStatus>) -> PrinterStatus {
        let Some(p) = previous else { return self };
        if self.id == 0 {
            self.id = p.id;
        }
        if self.name.is_empty() {
            self.name = p.name.clone();
        }
        if self.cover_url.is_none() {
            self.cover_url = p.cover_url.clone();
        }
        // A frame without AMS data means "unchanged", not "AMS removed".
        if self.ams.is_none() {
            self.ams = p.ams.clone();
        }
        if self.current_archive_id.is_none() {
            self.current_archive_id = p.current_archive_id;
        }
        self
    }
}

// ---------------------------------------------------------------- queue

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueItem {
    pub id: i64,
    pub printer_id: Option<i64>,
    pub target_model: Option<String>,
    pub archive_id: Option<i64>,
    pub library_file_id: Option<i64>,
    pub position: i64,
    pub scheduled_time: Option<String>,
    pub manual_start: bool,
    pub plate_id: Option<i64>,
    pub status: String,
    pub waiting_reason: Option<String>,
    pub error_message: Option<String>,
    pub archive_name: Option<String>,
    pub archive_thumbnail: Option<String>,
    pub library_file_name: Option<String>,
    pub library_file_thumbnail: Option<String>,
    pub printer_name: Option<String>,
    pub print_time_seconds: Option<i64>,
    pub filament_used_grams: Option<f64>,
    pub filament_type: Option<String>,
}

impl QueueItem {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            printer_id: v.i("printer_id"),
            target_model: v.s("target_model"),
            archive_id: v.i("archive_id"),
            library_file_id: v.i("library_file_id"),
            position: v.id("position", 0),
            scheduled_time: v.s("scheduled_time"),
            manual_start: v.bd("manual_start", false),
            plate_id: v.i("plate_id"),
            status: v.s("status").unwrap_or_else(|| "pending".into()),
            waiting_reason: v.s("waiting_reason"),
            error_message: v.s("error_message"),
            archive_name: v.s("archive_name"),
            archive_thumbnail: v.s("archive_thumbnail"),
            library_file_name: v.s("library_file_name"),
            library_file_thumbnail: v.s("library_file_thumbnail"),
            printer_name: v.s("printer_name"),
            print_time_seconds: v.i("print_time_seconds"),
            filament_used_grams: v.f("filament_used_grams"),
            filament_type: v.s("filament_type"),
        }
    }
    pub fn name(&self) -> String {
        self.archive_name.clone().or_else(|| self.library_file_name.clone()).unwrap_or_else(|| format!("#{}", self.id))
    }
}

// ---------------------------------------------------------------- library

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryFile {
    pub id: i64,
    pub folder_id: Option<i64>,
    pub filename: String,
    pub file_type: String,
    pub file_size: i64,
    pub thumbnail_path: Option<String>,
    pub print_count: i64,
    pub created_at: Option<String>,
    pub print_name: Option<String>,
    pub print_time_seconds: Option<i64>,
    pub filament_used_grams: Option<f64>,
    pub sliced_for_model: Option<String>,
    pub external_url: Option<String>,
    pub source_url: Option<String>,
}

impl LibraryFile {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            folder_id: v.i("folder_id"),
            filename: v.sd("filename"),
            file_type: v.sd("file_type"),
            file_size: v.id("file_size", 0),
            thumbnail_path: v.s("thumbnail_path"),
            print_count: v.id("print_count", 0),
            created_at: v.s("created_at"),
            print_name: v.s("print_name"),
            print_time_seconds: v.i("print_time_seconds"),
            filament_used_grams: v.f("filament_used_grams"),
            sliced_for_model: v.s("sliced_for_model"),
            external_url: v.s("external_url"),
            source_url: v.s("source_url"),
        }
    }
    pub fn name(&self) -> String {
        self.print_name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| self.filename.clone())
    }
    /// Sliced and ready for a printer.
    pub fn printable(&self) -> bool {
        let f = self.filename.to_lowercase();
        self.file_type.to_lowercase().contains("gcode") || f.ends_with(".gcode.3mf") || f.ends_with(".gcode")
    }
    /// A model Bambuddy's slicer can turn into something printable.
    pub fn sliceable(&self) -> bool {
        let (ft, f) = (self.file_type.to_lowercase(), self.filename.to_lowercase());
        !self.printable() && (ft == "stl" || ft == "3mf" || f.ends_with(".stl") || f.ends_with(".3mf"))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlateFilament {
    pub slot_id: i64,
    pub kind: String,
    pub color: String,
    pub used_grams: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plate {
    pub index: i64,
    pub name: Option<String>,
    pub object_count: i64,
    pub has_thumbnail: bool,
    pub print_time_seconds: Option<i64>,
    pub filament_used_grams: Option<f64>,
    pub filaments: Vec<PlateFilament>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plates {
    pub is_multi_plate: bool,
    pub plates: Vec<Plate>,
}

impl Plates {
    pub fn from(v: &Value) -> Self {
        Self {
            is_multi_plate: v.bd("is_multi_plate", false),
            plates: list(&v["plates"], |p| Plate {
                index: p.id("index", 1),
                name: p.s("name"),
                object_count: p.id("object_count", 0),
                has_thumbnail: p.bd("has_thumbnail", false),
                print_time_seconds: p.i("print_time_seconds"),
                filament_used_grams: p.f("filament_used_grams"),
                filaments: list(&p["filaments"], |f| PlateFilament { slot_id: f.id("slot_id", 0), kind: f.sd("type"), color: f.sd("color"), used_grams: f.fd("used_grams", 0.0) }),
            }),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilamentRequirement {
    /// 1-based filament slot in the project.
    pub slot_id: i64,
    pub kind: String,
    /// #RRGGBB
    pub color: String,
    pub used_grams: f64,
    pub used_in_plate: bool,
}

pub fn filament_requirements(v: &Value) -> Vec<FilamentRequirement> {
    list(&v["filaments"], |f| FilamentRequirement { slot_id: f.id("slot_id", 1), kind: f.sd("type"), color: f.sd("color"), used_grams: f.fd("used_grams", 0.0), used_in_plate: f.bd("used_in_plate", true) })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlicerPreset {
    pub id: String,
    pub name: String,
    pub source: String,
}

#[derive(Clone, Debug, Default)]
pub struct SlicerPresets {
    pub printers: Vec<SlicerPreset>,
    pub processes: Vec<SlicerPreset>,
    pub filaments: Vec<SlicerPreset>,
}

impl SlicerPresets {
    pub fn from(v: &Value) -> Self {
        let mut out = Self::default();
        for g in ["local", "orca_cloud", "cloud", "standard"] {
            let grp = v.o(g);
            let one = |k: &str| list(&grp[k], |p| SlicerPreset { id: p.sd("id"), name: p.sd("name"), source: p.s("source").unwrap_or_else(|| g.to_string()) });
            out.printers.extend(one("printer"));
            out.processes.extend(one("process"));
            out.filaments.extend(one("filament"));
        }
        out
    }
}

/// The few server settings PrintCtrl looks at.
#[derive(Clone, Debug, Default)]
pub struct ServerSettings {
    pub use_slicer_api: bool,
    /// JSON of drying presets per material; empty means the built-in ones.
    pub drying_presets: String,
    pub spoolman_enabled: bool,
    pub currency: String,
}

// ---------------------------------------------------------------- archive

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Archive {
    pub id: i64,
    pub printer_id: Option<i64>,
    pub filename: String,
    pub print_name: Option<String>,
    pub thumbnail_path: Option<String>,
    pub timelapse_path: Option<String>,
    pub plate_id: Option<i64>,
    pub print_time_seconds: Option<i64>,
    pub actual_time_seconds: Option<i64>,
    pub filament_used_grams: Option<f64>,
    pub filament_type: Option<String>,
    pub filament_color: Option<String>,
    pub layer_height: Option<f64>,
    pub total_layers: Option<i64>,
    pub status: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub created_at: Option<String>,
    pub failure_reason: Option<String>,
    pub notes: Option<String>,
    pub cost: Option<f64>,
    pub energy_kwh: Option<f64>,
    pub energy_cost: Option<f64>,
    pub run_count: i64,
    pub total_filament_actual_grams: Option<f64>,
    pub is_favorite: bool,
    pub tags: Option<String>,
    pub user_verdict: Option<String>,
    pub photos: Option<Vec<String>>,
    pub makerworld_url: Option<String>,
    pub designer: Option<String>,
    pub external_url: Option<String>,
}

impl Archive {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            printer_id: v.i("printer_id"),
            filename: v.sd("filename"),
            print_name: v.s("print_name"),
            thumbnail_path: v.s("thumbnail_path"),
            timelapse_path: v.s("timelapse_path"),
            plate_id: v.i("plate_id"),
            print_time_seconds: v.i("print_time_seconds"),
            actual_time_seconds: v.i("actual_time_seconds"),
            filament_used_grams: v.f("filament_used_grams"),
            filament_type: v.s("filament_type"),
            filament_color: v.s("filament_color"),
            layer_height: v.f("layer_height"),
            total_layers: v.i("total_layers"),
            status: v.sd("status"),
            started_at: v.s("started_at"),
            completed_at: v.s("completed_at"),
            created_at: v.s("created_at"),
            failure_reason: v.s("failure_reason"),
            notes: v.s("notes"),
            cost: v.f("cost"),
            energy_kwh: v.f("energy_kwh"),
            energy_cost: v.f("energy_cost"),
            run_count: v.id("run_count", 0),
            total_filament_actual_grams: v.f("total_filament_actual_grams"),
            is_favorite: v.bd("is_favorite", false),
            tags: v.s("tags"),
            user_verdict: v.s("user_verdict"),
            photos: v.get("photos").filter(|p| p.is_array()).map(|_| strings(v, "photos")),
            makerworld_url: v.s("makerworld_url"),
            designer: v.s("designer"),
            external_url: v.s("external_url"),
        }
    }
    pub fn name(&self) -> String {
        self.print_name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| self.filename.clone())
    }
}

#[derive(Clone, Debug, Default)]
pub struct ArchiveStats {
    pub total_prints: i64,
    pub successful_prints: i64,
    pub failed_prints: i64,
    pub cancelled_prints: i64,
    pub total_print_time_hours: f64,
    pub total_filament_grams: f64,
    pub total_cost: f64,
    pub total_energy_kwh: f64,
    pub total_energy_cost: f64,
    pub prints_by_filament_type: Vec<(String, i64)>,
}

impl ArchiveStats {
    pub fn from(v: &Value) -> Self {
        let mut by: Vec<(String, i64)> = v.o("prints_by_filament_type").as_object().map(|m| m.iter().map(|(k, x)| (k.clone(), x.as_i64().unwrap_or(0))).collect()).unwrap_or_default();
        by.sort_by(|a, b| b.1.cmp(&a.1));
        Self {
            total_prints: v.id("total_prints", 0),
            successful_prints: v.id("successful_prints", 0),
            failed_prints: v.id("failed_prints", 0),
            cancelled_prints: v.id("cancelled_prints", 0),
            total_print_time_hours: v.fd("total_print_time_hours", 0.0),
            total_filament_grams: v.fd("total_filament_grams", 0.0),
            total_cost: v.fd("total_cost", 0.0),
            total_energy_kwh: v.fd("total_energy_kwh", 0.0),
            total_energy_cost: v.fd("total_energy_cost", 0.0),
            prints_by_filament_type: by,
        }
    }
}

// ---------------------------------------------------------------- maintenance and plugs

#[derive(Clone, Debug, Default)]
pub struct MaintenanceItem {
    pub id: i64,
    pub name: String,
    pub wiki_url: Option<String>,
    pub enabled: bool,
    pub interval_hours: f64,
    pub interval_type: String,
    pub hours_since: f64,
    pub hours_until_due: f64,
    pub days_since: Option<f64>,
    pub days_until_due: Option<f64>,
    pub is_due: bool,
    pub is_warning: bool,
    pub last_performed_at: Option<String>,
}

impl MaintenanceItem {
    pub fn by_days(&self) -> bool {
        self.interval_type == "days"
    }
    /// How far along the interval is, 0..1+.
    pub fn progress(&self) -> f64 {
        if self.interval_hours <= 0.0 {
            return 0.0;
        }
        let since = if self.by_days() { self.days_since.unwrap_or(0.0) } else { self.hours_since };
        since / self.interval_hours
    }
}

#[derive(Clone, Debug, Default)]
pub struct MaintenanceOverview {
    pub total_print_hours: f64,
    pub items: Vec<MaintenanceItem>,
}

#[derive(Clone, Debug, Default)]
pub struct SmartPlug {
    pub id: i64,
    pub name: String,
    pub plug_type: String,
    pub ha_entity_id: Option<String>,
}

impl SmartPlug {
    /// MQTT plugs only report; Home Assistant scripts can't be switched either.
    pub fn switchable(&self) -> bool {
        self.plug_type != "mqtt" && !self.ha_entity_id.as_deref().unwrap_or("").starts_with("script.")
    }
}

#[derive(Clone, Debug, Default)]
pub struct PlugStatus {
    pub on: bool,
    pub reachable: bool,
    pub power: Option<f64>,
    pub today: Option<f64>,
}

// ---------------------------------------------------------------- objects, AI, SD card

#[derive(Clone, Debug, Default)]
pub struct PrintObject {
    pub id: i64,
    pub name: String,
    pub skipped: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ObicoPrinter {
    /// "safe", "warning", "failure" or "unknown".
    pub verdict: String,
    pub score: f64,
}

#[derive(Clone, Debug, Default)]
pub struct PrinterFile {
    pub name: String,
    pub is_directory: bool,
    pub size: i64,
    pub path: String,
    pub mtime: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct PrinterFiles {
    pub path: String,
    pub files: Vec<PrinterFile>,
}

#[derive(Clone, Debug, Default)]
pub struct SlotAssignment {
    pub printer_id: i64,
    pub printer_name: Option<String>,
    pub ams_id: i64,
    pub tray_id: i64,
    pub spoolman_spool_id: i64,
}

impl SlotAssignment {
    fn from(v: &Value) -> Self {
        Self { printer_id: v.id("printer_id", 0), printer_name: v.s("printer_name"), ams_id: v.id("ams_id", 0), tray_id: v.id("tray_id", 0), spoolman_spool_id: v.id("spoolman_spool_id", 0) }
    }
}

// ---------------------------------------------------------------- history and info

#[derive(Clone, Debug, Default)]
pub struct HeaterPoint {
    pub at_ms: i64,
    pub value: Option<f64>,
    pub target: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct HeaterSeries {
    /// "nozzle", "nozzle_2", "bed" or "chamber".
    pub sensor_kind: String,
    pub data: Vec<HeaterPoint>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub avg: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct AmsHistory {
    pub ams_id: i64,
    /// (at ms, humidity, temperature)
    pub data: Vec<(i64, Option<f64>, Option<f64>)>,
    pub min_humidity: Option<f64>,
    pub max_humidity: Option<f64>,
    pub avg_humidity: Option<f64>,
    pub min_temperature: Option<f64>,
    pub max_temperature: Option<f64>,
    pub avg_temperature: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct FirmwareInfo {
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_notes: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct KProfile {
    pub slot_id: i64,
    pub extruder_id: i64,
    pub nozzle_id: String,
    pub nozzle_diameter: String,
    pub filament_id: String,
    pub name: String,
    pub k_value: String,
    pub setting_id: Option<String>,
}

/// Bambuddy stores times in UTC; some come back without an offset. Unix ms.
pub fn parse_instant(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let with_zone = if t.ends_with('Z') || t.ends_with('z') || t[10.min(t.len())..].contains('+') || t[10.min(t.len())..].rfind('-').is_some() { t.to_string() } else { format!("{t}Z") };
    gtk::glib::DateTime::from_iso8601(&with_zone, None).ok().map(|d| d.to_unix() * 1000 + (d.microsecond() / 1000) as i64)
}

// ---------------------------------------------------------------- calls

impl Api {
    pub async fn version(&self) -> Result<String, ApiError> {
        Ok(self.get("updates/version", &[]).await?.sd("version"))
    }
    /// (auth enabled, requires setup)
    pub async fn auth_status(&self) -> Result<bool, ApiError> {
        Ok(self.get("auth/status", &[]).await?.bd("auth_enabled", true))
    }
    pub async fn printers(&self) -> Result<Vec<Printer>, ApiError> {
        let v = self.get("printers/", &[]).await?;
        if !v.is_array() {
            return Err(ApiError::NotThisServer(false));
        }
        Ok(list(&v, Printer::from))
    }
    pub async fn status(&self, id: i64) -> Result<PrinterStatus, ApiError> {
        Ok(PrinterStatus::from(&self.get(&format!("printers/{id}/status"), &[]).await?))
    }
    /// When the archive entry started (Unix ms).
    pub async fn archive_started(&self, id: i64) -> Result<Option<i64>, ApiError> {
        Ok(self.get(&format!("archives/{id}"), &[]).await?.s("started_at").and_then(|s| parse_instant(&s)))
    }
    pub fn cover_url(&self, printer: i64) -> url::Url {
        self.url(&format!("printers/{printer}/cover"), &q(&[("view", "top".into())]))
    }

    // ---- controls (need "Control Printer")
    pub async fn pause(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/print/pause"), &[]).await.map(|_| ())
    }
    pub async fn resume(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/print/resume"), &[]).await.map(|_| ())
    }
    pub async fn stop(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/print/stop"), &[]).await.map(|_| ())
    }
    pub async fn set_speed(&self, id: i64, level: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/print-speed"), &q(&[("mode", level.to_string())])).await.map(|_| ())
    }
    pub async fn set_light(&self, id: i64, on: bool) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/chamber-light"), &q(&[("on", on.to_string())])).await.map(|_| ())
    }
    /// `fan` is "part", "aux" or "chamber"; percent 0-100.
    pub async fn set_fan(&self, id: i64, fan: &str, percent: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/fan-speed"), &q(&[("fan", fan.to_string()), ("speed", percent.clamp(0, 100).to_string())])).await.map(|_| ())
    }
    pub async fn start_drying(&self, id: i64, ams: i64, temp: i64, hours: i64, filament: &str, rotate: bool) -> Result<(), ApiError> {
        self.action(
            &format!("printers/{id}/drying/start"),
            &q(&[("ams_id", ams.to_string()), ("temp", temp.clamp(45, 85).to_string()), ("duration", hours.clamp(1, 24).to_string()), ("filament", filament.to_string()), ("rotate_tray", rotate.to_string())]),
        )
        .await
        .map(|_| ())
    }
    pub async fn stop_drying(&self, id: i64, ams: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/drying/stop"), &q(&[("ams_id", ams.to_string())])).await.map(|_| ())
    }
    pub async fn clear_hms(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/hms/clear"), &[]).await.map(|_| ())
    }
    pub async fn clear_plate(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/clear-plate"), &[]).await.map(|_| ())
    }
    pub async fn set_nozzle_temp(&self, id: i64, target: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/temperature/nozzle"), &q(&[("target", target.clamp(0, 320).to_string())])).await.map(|_| ())
    }
    pub async fn set_bed_temp(&self, id: i64, target: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/temperature/bed"), &q(&[("target", target.clamp(0, 140).to_string())])).await.map(|_| ())
    }
    pub async fn home_axes(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/home-axes"), &[]).await.map(|_| ())
    }
    pub async fn jog_xy(&self, id: i64, x: f64, y: f64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/xy-jog"), &q(&[("x", x.to_string()), ("y", y.to_string())])).await.map(|_| ())
    }
    /// Positive moves the bed away from the nozzle.
    pub async fn jog_bed(&self, id: i64, mm: f64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/bed-jog"), &q(&[("distance", mm.to_string())])).await.map(|_| ())
    }
    /// Positive extrudes, negative retracts.
    pub async fn jog_extruder(&self, id: i64, mm: f64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/extruder-jog"), &q(&[("distance", mm.to_string())])).await.map(|_| ())
    }
    /// `tray` is the global tray: AMS × 4 + slot, or 254 for the external spool.
    pub async fn load_filament(&self, id: i64, tray: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/ams/load"), &q(&[("tray_id", tray.to_string())])).await.map(|_| ())
    }
    pub async fn unload_filament(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/ams/unload"), &[]).await.map(|_| ())
    }
    pub async fn refresh_slot(&self, id: i64, ams: i64, slot: i64) -> Result<(), ApiError> {
        self.action(&format!("printers/{id}/ams/{ams}/slot/{slot}/refresh"), &[]).await.map(|_| ())
    }
    pub async fn print_objects(&self, id: i64) -> Result<Vec<PrintObject>, ApiError> {
        let v = self.get(&format!("printers/{id}/print/objects"), &[]).await?;
        Ok(list(&v["objects"], |o| PrintObject { id: o.id("id", 0), name: o.sd("name"), skipped: o.bd("skipped", false) }))
    }
    pub async fn skip_objects(&self, id: i64, ids: &[i64]) -> Result<(), ApiError> {
        self.post(&format!("printers/{id}/print/skip-objects"), &[], json!(ids)).await.map(|_| ())
    }
    /// Obico's verdict per printer id, when its detection is on.
    pub async fn obico(&self) -> Result<Option<std::collections::HashMap<i64, ObicoPrinter>>, ApiError> {
        let v = self.get("obico/printer-status", &[]).await?;
        if !v.bd("enabled", false) {
            return Ok(None);
        }
        let m = v.o("per_printer").as_object().map(|m| {
            m.iter().filter_map(|(k, x)| Some((k.parse::<i64>().ok()?, ObicoPrinter { verdict: x.s("class").unwrap_or_else(|| "unknown".into()), score: x.fd("score", 0.0) }))).collect()
        });
        Ok(m)
    }

    // ---- maintenance and plugs
    pub async fn maintenance(&self, id: i64) -> Result<MaintenanceOverview, ApiError> {
        let v = self.get(&format!("maintenance/printers/{id}"), &[]).await?;
        Ok(MaintenanceOverview {
            total_print_hours: v.fd("total_print_hours", 0.0),
            items: list(&v["maintenance_items"], |m| MaintenanceItem {
                id: m.id("id", 0),
                name: m.sd("maintenance_type_name"),
                wiki_url: m.s("maintenance_type_wiki_url"),
                enabled: m.bd("enabled", true),
                interval_hours: m.fd("interval_hours", 0.0),
                interval_type: m.s("interval_type").unwrap_or_else(|| "hours".into()),
                hours_since: m.fd("hours_since_maintenance", 0.0),
                hours_until_due: m.fd("hours_until_due", 0.0),
                days_since: m.f("days_since_maintenance"),
                days_until_due: m.f("days_until_due"),
                is_due: m.bd("is_due", false),
                is_warning: m.bd("is_warning", false),
                last_performed_at: m.s("last_performed_at"),
            }),
        })
    }
    pub async fn perform_maintenance(&self, item: i64) -> Result<(), ApiError> {
        self.post(&format!("maintenance/items/{item}/perform"), &[], json!({})).await.map(|_| ())
    }
    pub async fn plug_for(&self, id: i64) -> Result<Option<SmartPlug>, ApiError> {
        let text = self.text(reqwest::Method::GET, &format!("smart-plugs/by-printer/{id}"), &[], None).await?;
        if text.trim().is_empty() || text.trim() == "null" {
            return Ok(None);
        }
        let v: Value = serde_json::from_str(&text).map_err(|_| ApiError::NotThisServer(false))?;
        Ok(Some(SmartPlug { id: v.id("id", 0), name: v.sd("name"), plug_type: v.sd("plug_type"), ha_entity_id: v.s("ha_entity_id") }))
    }
    pub async fn plug_status(&self, plug: i64) -> Result<PlugStatus, ApiError> {
        let v = self.get(&format!("smart-plugs/{plug}/status"), &[]).await?;
        Ok(PlugStatus { on: v.sd("state").eq_ignore_ascii_case("on"), reachable: v.bd("reachable", true), power: v.o("energy").f("power"), today: v.o("energy").f("today") })
    }
    pub async fn switch_plug(&self, plug: i64, on: bool) -> Result<(), ApiError> {
        self.post(&format!("smart-plugs/{plug}/control"), &[], json!({"action": if on { "on" } else { "off" }})).await.map(|_| ())
    }

    // ---- settings
    pub async fn settings(&self) -> Result<ServerSettings, ApiError> {
        let v = self.get("settings", &[]).await?;
        let s = ServerSettings { use_slicer_api: v.bd("use_slicer_api", false), drying_presets: v.sd("drying_presets"), spoolman_enabled: v.bd("spoolman_enabled", false), currency: v.s("currency").unwrap_or_else(|| "USD".into()) };
        self.currency_store(&s.currency);
        self.inventory_mode_store(s.spoolman_enabled);
        Ok(s)
    }
    /// The currency Bambuddy counts costs in, or None when it can't be read.
    pub async fn currency(&self) -> Option<String> {
        if let Some(c) = self.currency_cached() {
            return Some(c);
        }
        self.settings().await.ok().map(|s| s.currency)
    }

    // ---- Spoolman through Bambuddy
    pub async fn slot_assignments(&self, printer: Option<i64>) -> Result<Vec<SlotAssignment>, ApiError> {
        let query = printer.map(|p| vec![("printer_id", p.to_string())]).unwrap_or_default();
        Ok(list(&self.get("spoolman/inventory/slot-assignments/all", &query).await?, SlotAssignment::from))
    }
    pub async fn assign_slot(&self, spool: i64, printer: i64, ams: i64, tray: i64) -> Result<(), ApiError> {
        self.post("spoolman/inventory/slot-assignments", &[], json!({"spoolman_spool_id": spool, "printer_id": printer, "ams_id": ams, "tray_id": tray})).await.map(|_| ())
    }
    pub async fn unassign_slot(&self, spool: i64) -> Result<(), ApiError> {
        self.delete(&format!("spoolman/inventory/slot-assignments/{spool}"), &[]).await.map(|_| ())
    }

    // ---- tokens for the camera and the live updates socket
    pub async fn camera_token(&self, fresh: bool) -> Result<String, ApiError> {
        if !fresh {
            if let Some(t) = self.token_cached("camera") {
                return Ok(t);
            }
        }
        let v = self.action("printers/camera/stream-token", &[]).await?;
        let t = v.s("token").ok_or(ApiError::NotThisServer(false))?;
        self.token_store("camera", &t);
        Ok(t)
    }
    pub async fn socket_token(&self, fresh: bool) -> Result<String, ApiError> {
        if !fresh {
            if let Some(t) = self.token_cached("socket") {
                return Ok(t);
            }
        }
        let v = self.action("auth/ws-token", &[]).await?;
        let t = v.s("token").ok_or(ApiError::NotThisServer(false))?;
        self.token_store("socket", &t);
        Ok(t)
    }
    pub fn camera_stream_url(&self, id: i64, token: &str, fps: u32) -> url::Url {
        self.url(&format!("printers/{id}/camera/stream"), &q(&[("fps", fps.to_string()), ("token", token.to_string())]))
    }
    pub fn camera_snapshot_url(&self, id: i64, token: &str) -> url::Url {
        self.url(&format!("printers/{id}/camera/snapshot"), &q(&[("token", token.to_string())]))
    }

    // ---- queue (changes need "Manage Queue")
    pub async fn queue(&self) -> Result<Vec<QueueItem>, ApiError> {
        let (qa, qb) = (q(&[("status", "printing".into())]), q(&[("status", "pending".into())]));
        let (printing, pending) = futures_util::join!(self.get("queue/", &qa), self.get("queue/", &qb));
        let mut out = list(&printing?, QueueItem::from);
        out.extend(list(&pending?, QueueItem::from));
        Ok(out)
    }
    pub async fn add_to_queue(&self, body: Value) -> Result<QueueItem, ApiError> {
        Ok(QueueItem::from(&self.post("queue/", &[], body).await?))
    }
    pub async fn update_queue_item(&self, id: i64, body: Value) -> Result<(), ApiError> {
        self.send("PATCH", &format!("queue/{id}"), &[], Some(body)).await.map(|_| ())
    }
    pub async fn remove_queue_item(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("queue/{id}"), &[]).await.map(|_| ())
    }
    pub async fn reorder_queue(&self, order: &[i64]) -> Result<(), ApiError> {
        let items: Vec<Value> = order.iter().enumerate().map(|(i, id)| json!({"id": id, "position": i + 1})).collect();
        self.post("queue/reorder", &[], json!({"items": items})).await.map(|_| ())
    }
    /// Starts a job that waits for a manual start. A 409 means not enough filament.
    pub async fn start_queue_item(&self, id: i64, anyway: bool) -> Result<(), ApiError> {
        let query = if anyway { q(&[("skip_filament_check", "true".into())]) } else { vec![] };
        self.action(&format!("queue/{id}/start"), &query).await.map(|_| ())
    }
    pub fn queue_thumbnail_url(&self, item: &QueueItem) -> Option<url::Url> {
        if item.archive_thumbnail.is_some() {
            if let Some(a) = item.archive_id {
                return Some(match item.plate_id {
                    Some(p) => self.url(&format!("archives/{a}/plate-thumbnail/{p}"), &[]),
                    None => self.url(&format!("archives/{a}/thumbnail"), &[]),
                });
            }
        }
        if item.library_file_thumbnail.is_some() {
            if let Some(f) = item.library_file_id {
                return Some(match item.plate_id {
                    Some(p) => self.url(&format!("library/files/{f}/plate-thumbnail/{p}"), &[]),
                    None => self.url(&format!("library/files/{f}/thumbnail"), &[]),
                });
            }
        }
        None
    }

    // ---- library
    pub async fn library_files(&self) -> Result<Vec<LibraryFile>, ApiError> {
        Ok(list(&self.get("library/files", &q(&[("include_root", "false".into())])).await?, LibraryFile::from))
    }
    pub async fn plates(&self, id: i64, archive: bool) -> Result<Plates, ApiError> {
        let path = if archive { format!("archives/{id}/plates") } else { format!("library/files/{id}/plates") };
        Ok(Plates::from(&self.get(&path, &[]).await?))
    }
    pub async fn filament_requirements(&self, id: i64, plate: Option<i64>, archive: bool) -> Result<Vec<FilamentRequirement>, ApiError> {
        let path = if archive { format!("archives/{id}/filament-requirements") } else { format!("library/files/{id}/filament-requirements") };
        let query = plate.map(|p| vec![("plate_id", p.to_string())]).unwrap_or_default();
        Ok(filament_requirements(&self.get(&path, &query).await?))
    }
    pub fn library_thumbnail_url(&self, f: &LibraryFile) -> Option<url::Url> {
        f.thumbnail_path.as_ref().map(|_| self.url(&format!("library/files/{}/thumbnail", f.id), &[]))
    }
    pub fn plate_thumbnail_url(&self, id: i64, plate: i64, archive: bool) -> url::Url {
        self.url(&if archive { format!("archives/{id}/plate-thumbnail/{plate}") } else { format!("library/files/{id}/plate-thumbnail/{plate}") }, &[])
    }
    /// Uploads a file to the library (into `folder`, or the top). Needs "Manage Library". Returns its id.
    pub async fn upload_library(&self, name: &str, data: Vec<u8>, folder: Option<i64>) -> Result<i64, ApiError> {
        let query = folder.map(|f| vec![("folder_id", f.to_string())]).unwrap_or_default();
        Ok(self.upload("library/files", &query, name, data, "application/octet-stream").await?.id("id", 0))
    }
    pub async fn presets(&self) -> Result<SlicerPresets, ApiError> {
        Ok(SlicerPresets::from(&self.get("slicer/presets", &[]).await?))
    }
    /// Starts slicing; returns the job id.
    pub async fn slice(&self, file: i64, body: Value) -> Result<i64, ApiError> {
        Ok(self.post(&format!("library/files/{file}/slice"), &[], body).await?.id("job_id", 0))
    }
    /// (status, result library file id, error detail)
    pub async fn slice_job(&self, job: i64) -> Result<(String, Option<i64>, Option<String>), ApiError> {
        let v = self.get(&format!("slice-jobs/{job}"), &[]).await?;
        Ok((v.sd("status"), v.o("result").i("library_file_id"), v.s("error_detail")))
    }

    // ---- SD card
    pub async fn printer_files(&self, id: i64, path: &str) -> Result<PrinterFiles, ApiError> {
        let v = self.get(&format!("printers/{id}/files"), &q(&[("path", path.to_string())])).await?;
        Ok(PrinterFiles {
            path: v.s("path").unwrap_or_else(|| "/".into()),
            files: list(&v["files"], |f| PrinterFile { name: f.sd("name"), is_directory: f.bd("is_directory", false), size: f.id("size", 0), path: f.sd("path"), mtime: f.s("mtime") }),
        })
    }
    /// (used, free) bytes.
    pub async fn printer_storage(&self, id: i64) -> Result<(Option<i64>, Option<i64>), ApiError> {
        let v = self.get(&format!("printers/{id}/storage"), &[]).await?;
        Ok((v.i("used_bytes"), v.i("free_bytes")))
    }
    pub fn printer_file_url(&self, id: i64, path: &str) -> url::Url {
        self.url(&format!("printers/{id}/files/download"), &q(&[("path", path.to_string())]))
    }
    pub async fn delete_printer_file(&self, id: i64, path: &str) -> Result<(), ApiError> {
        self.delete(&format!("printers/{id}/files"), &q(&[("path", path.to_string())])).await.map(|_| ())
    }

    // ---- archive
    pub async fn archives(&self, offset: i64, limit: i64, printer: Option<i64>) -> Result<Vec<Archive>, ApiError> {
        let mut query = q(&[("offset", offset.to_string()), ("limit", limit.to_string())]);
        if let Some(p) = printer {
            query.push(("printer_id", p.to_string()));
        }
        Ok(list(&self.get("archives/", &query).await?, Archive::from))
    }
    pub async fn search_archives(&self, text: &str, status: Option<&str>, offset: i64, limit: i64) -> Result<Vec<Archive>, ApiError> {
        let mut query = q(&[("q", text.to_string())]);
        if let Some(s) = status {
            query.push(("status", s.to_string()));
        }
        query.push(("offset", offset.to_string()));
        query.push(("limit", limit.to_string()));
        Ok(list(&self.get("archives/search", &query).await?, Archive::from))
    }
    pub async fn archive(&self, id: i64) -> Result<Archive, ApiError> {
        Ok(Archive::from(&self.get(&format!("archives/{id}"), &[]).await?))
    }
    pub async fn stats(&self, from: Option<&str>, to: Option<&str>) -> Result<ArchiveStats, ApiError> {
        let mut query = vec![];
        if let Some(f) = from {
            query.push(("date_from", f.to_string()));
        }
        if let Some(t) = to {
            query.push(("date_to", t.to_string()));
        }
        Ok(ArchiveStats::from(&self.get("archives/stats", &query).await?))
    }
    pub fn archive_thumbnail_url(&self, a: &Archive) -> Option<url::Url> {
        a.thumbnail_path.as_ref().map(|_| self.url(&format!("archives/{}/thumbnail", a.id), &[]))
    }
    // ---- history and info (PrinterInfoApi)
    pub async fn sensor_history(&self, id: i64, hours: i64) -> Result<Vec<HeaterSeries>, ApiError> {
        let v = self.get(&format!("printer-sensor-history/{id}"), &q(&[("hours", hours.clamp(1, 168).to_string())])).await?;
        Ok(list(&v["series"], |s| HeaterSeries {
            sensor_kind: s.sd("sensor_kind"),
            data: list(&s["data"], |p| HeaterPoint { at_ms: p.s("recorded_at").and_then(|t| parse_instant(&t)).unwrap_or(0), value: p.f("value"), target: p.f("target") }),
            min: s.f("min_value"),
            max: s.f("max_value"),
            avg: s.f("avg_value"),
        }))
    }
    pub async fn ams_history(&self, id: i64, ams: i64, hours: i64) -> Result<AmsHistory, ApiError> {
        let v = self.get(&format!("ams-history/{id}/{ams}"), &q(&[("hours", hours.clamp(1, 168).to_string())])).await?;
        Ok(AmsHistory {
            ams_id: ams,
            data: list(&v["data"], |p| (p.s("recorded_at").and_then(|t| parse_instant(&t)).unwrap_or(0), p.f("humidity"), p.f("temperature"))),
            min_humidity: v.f("min_humidity"),
            max_humidity: v.f("max_humidity"),
            avg_humidity: v.f("avg_humidity"),
            min_temperature: v.f("min_temperature"),
            max_temperature: v.f("max_temperature"),
            avg_temperature: v.f("avg_temperature"),
        })
    }
    pub async fn firmware(&self, id: i64) -> Result<FirmwareInfo, ApiError> {
        let v = self.get(&format!("firmware/updates/{id}"), &[]).await?;
        Ok(FirmwareInfo { current_version: v.s("current_version"), latest_version: v.s("latest_version"), update_available: v.bd("update_available", false), release_notes: v.s("release_notes") })
    }
    /// Pressure advance profiles for one nozzle size ("0.4"), and the printer's nozzle size.
    pub async fn k_profiles(&self, id: i64, nozzle: &str) -> Result<(Vec<KProfile>, String), ApiError> {
        let v = self.get(&format!("printers/{id}/kprofiles/"), &q(&[("nozzle_diameter", nozzle.to_string())])).await?;
        Ok((
            list(&v["profiles"], |p| KProfile {
                slot_id: p.id("slot_id", 0),
                extruder_id: p.id("extruder_id", 0),
                nozzle_id: p.sd("nozzle_id"),
                nozzle_diameter: p.sd("nozzle_diameter"),
                filament_id: p.sd("filament_id"),
                name: p.sd("name"),
                k_value: p.sd("k_value"),
                setting_id: p.s("setting_id"),
            }),
            v.sd("nozzle_diameter"),
        ))
    }
    pub async fn k_profile_notes(&self, id: i64) -> Result<std::collections::HashMap<String, String>, ApiError> {
        let v = self.get(&format!("printers/{id}/kprofiles/notes"), &[]).await?;
        Ok(v.o("notes").as_object().map(|m| m.iter().filter_map(|(k, x)| Some((k.clone(), x.as_str()?.to_string()))).collect()).unwrap_or_default())
    }
}
