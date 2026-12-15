// SPDX-License-Identifier: GPL-3.0-only
//! The rest of Bambuddy: editing the print history, the library's folders and trash, a print's
//! result and photos, model links, spool usage, scheduled drying, the review queue, projects and
//! Bambuddy's own spool inventory (ArchiveLibraryApi.kt, ReviewApi.kt, ProjectsApi.kt, InventoryApi.kt).
// The models keep the fields Bambuddy sends that the screens don't show (yet).
#![allow(dead_code)]

use serde_json::{Value, json};

use super::bambuddy::{Archive, LibraryFile, SlotAssignment};
use super::{Api, ApiError, J, JD};

fn list<T>(v: &Value, f: impl Fn(&Value) -> T) -> Vec<T> {
    v.items().iter().map(f).collect()
}

fn opt_str(s: &str) -> Value {
    let t = s.trim();
    if t.is_empty() { Value::Null } else { Value::String(t.to_string()) }
}

/// Tags as Bambuddy stores them: one comma-separated string.
pub fn parse_tags(tags: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for t in tags.unwrap_or("").split(',').map(|t| t.trim()).filter(|t| !t.is_empty()) {
        if !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct LibraryFolder {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    pub external_readonly: bool,
    pub file_count: i64,
    pub children: Vec<LibraryFolder>,
}

impl LibraryFolder {
    fn from(v: &Value) -> Self {
        Self { id: v.id("id", 0), name: v.sd("name"), parent_id: v.i("parent_id"), external_readonly: v.bd("external_readonly", false), file_count: v.id("file_count", 0), children: list(&v["children"], LibraryFolder::from) }
    }
}

/// Every folder in the tree, depth-first, with how deep it sits.
pub fn flatten_tree(folders: &[LibraryFolder], depth: usize) -> Vec<(LibraryFolder, usize)> {
    let mut out = vec![];
    for f in folders {
        out.push((f.clone(), depth));
        out.extend(flatten_tree(&f.children, depth + 1));
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct TrashedFile {
    pub id: i64,
    pub filename: String,
    pub file_size: i64,
    pub folder_name: Option<String>,
    pub deleted_at: Option<String>,
    pub auto_purge_at: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SpoolUsage {
    pub id: i64,
    pub print_name: Option<String>,
    pub weight_used: f64,
    pub percent_used: i64,
    pub status: String,
    pub cost: Option<f64>,
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ScheduledDrying {
    pub id: i64,
    pub printer_id: i64,
    pub ams_id: i64,
    pub temp: i64,
    pub duration_hours: i64,
    pub filament: String,
    pub start_after: Option<String>,
    /// pending, running, failed.
    pub status: String,
    pub waiting_reason: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct PendingUpload {
    pub id: i64,
    pub filename: String,
    pub display_name: String,
    pub file_size: i64,
    pub source_ip: Option<String>,
    pub uploaded_at: Option<String>,
}

impl PendingUpload {
    pub fn name(&self) -> String {
        if self.display_name.trim().is_empty() { self.filename.clone() } else { self.display_name.clone() }
    }
}

// ---------------------------------------------------------------- projects

#[derive(Clone, Debug, Default)]
pub struct ProjectBrief {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub color: Option<String>,
    pub status: String,
    pub target_count: Option<i64>,
    pub target_parts_count: Option<i64>,
    pub due_date: Option<String>,
    pub priority: String,
    pub archive_count: i64,
    pub completed_count: i64,
    pub failed_count: i64,
    pub queue_count: i64,
    pub progress_percent: Option<f64>,
    pub parent_id: Option<i64>,
    pub child_count: i64,
    pub cover_image_filename: Option<String>,
    /// An archive of the project with a picture, for a card without a cover.
    pub thumb_archive: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectStats {
    pub total_archives: i64,
    pub total_items: i64,
    pub completed_prints: i64,
    pub failed_prints: i64,
    pub queued_prints: i64,
    pub in_progress_prints: i64,
    pub total_print_time_hours: f64,
    pub total_filament_grams: f64,
    pub progress_percent: Option<f64>,
    pub parts_progress_percent: Option<f64>,
    pub estimated_cost: f64,
    pub total_energy_cost: f64,
    pub bom_cost: f64,
    pub remaining_prints: Option<i64>,
    pub remaining_parts: Option<i64>,
}

impl ProjectStats {
    fn from(v: &Value) -> Self {
        Self {
            total_archives: v.id("total_archives", 0),
            total_items: v.id("total_items", 0),
            completed_prints: v.id("completed_prints", 0),
            failed_prints: v.id("failed_prints", 0),
            queued_prints: v.id("queued_prints", 0),
            in_progress_prints: v.id("in_progress_prints", 0),
            total_print_time_hours: v.fd("total_print_time_hours", 0.0),
            total_filament_grams: v.fd("total_filament_grams", 0.0),
            progress_percent: v.f("progress_percent"),
            parts_progress_percent: v.f("parts_progress_percent"),
            estimated_cost: v.fd("estimated_cost", 0.0),
            total_energy_cost: v.fd("total_energy_cost", 0.0),
            bom_cost: v.fd("bom_cost", 0.0),
            remaining_prints: v.i("remaining_prints"),
            remaining_parts: v.i("remaining_parts"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProjectChild {
    pub id: i64,
    pub name: String,
    pub color: Option<String>,
    pub status: String,
    pub progress_percent: Option<f64>,
    pub total_archives: i64,
    pub completed_prints: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub color: Option<String>,
    pub status: String,
    pub target_count: Option<i64>,
    pub target_parts_count: Option<i64>,
    pub notes: Option<String>,
    pub tags: Option<String>,
    pub due_date: Option<String>,
    pub priority: String,
    pub budget: Option<f64>,
    pub parent_id: Option<i64>,
    pub parent_name: Option<String>,
    pub children: Vec<ProjectChild>,
    pub stats: Option<ProjectStats>,
    pub rollup_stats: Option<ProjectStats>,
    pub url: Option<String>,
    pub cover_image_filename: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct BomItem {
    pub id: i64,
    pub name: String,
    pub quantity_needed: i64,
    pub quantity_acquired: i64,
    pub unit_price: Option<f64>,
    pub sourcing_url: Option<String>,
    pub archive_name: Option<String>,
    pub remarks: Option<String>,
    pub is_complete: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TimelineEvent {
    pub event_type: String,
    pub timestamp: Option<String>,
    pub title: String,
    pub description: Option<String>,
}

// ---------------------------------------------------------------- inventory

/// A spool in Bambuddy's own inventory (or Spoolman through Bambuddy).
#[derive(Clone, Debug, Default)]
pub struct InventorySpool {
    pub id: i64,
    pub material: String,
    pub subtype: Option<String>,
    pub color_name: Option<String>,
    /// RRGGBBAA.
    pub rgba: Option<String>,
    pub extra_colors: Option<String>,
    pub brand: Option<String>,
    pub label_weight: i64,
    pub core_weight: i64,
    pub weight_used: f64,
    pub note: Option<String>,
    pub cost_per_kg: Option<f64>,
    pub weight_locked: bool,
    pub last_scale_weight: Option<i64>,
    pub last_weighed_at: Option<String>,
    pub storage_location: Option<String>,
    pub category: Option<String>,
    pub slicer_filament_name: Option<String>,
    pub nozzle_temp_min: Option<i64>,
    pub nozzle_temp_max: Option<i64>,
    pub tag_uid: Option<String>,
    pub tray_uuid: Option<String>,
    pub last_used: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: Option<String>,
}

impl InventorySpool {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            material: v.sd("material"),
            subtype: v.s("subtype"),
            color_name: v.s("color_name"),
            rgba: v.s("rgba"),
            extra_colors: v.s("extra_colors"),
            brand: v.s("brand"),
            label_weight: v.id("label_weight", 1000),
            core_weight: v.id("core_weight", 250),
            weight_used: v.fd("weight_used", 0.0),
            note: v.s("note"),
            cost_per_kg: v.f("cost_per_kg"),
            weight_locked: v.bd("weight_locked", false),
            last_scale_weight: v.i("last_scale_weight"),
            last_weighed_at: v.s("last_weighed_at"),
            storage_location: v.s("storage_location"),
            category: v.s("category"),
            slicer_filament_name: v.s("slicer_filament_name"),
            nozzle_temp_min: v.i("nozzle_temp_min"),
            nozzle_temp_max: v.i("nozzle_temp_max"),
            tag_uid: v.s("tag_uid"),
            tray_uuid: v.s("tray_uuid"),
            last_used: v.s("last_used"),
            archived_at: v.s("archived_at"),
            created_at: v.s("created_at"),
        }
    }
    pub fn archived(&self) -> bool {
        self.archived_at.is_some()
    }
    pub fn remaining(&self) -> f64 {
        (self.label_weight as f64 - self.weight_used).max(0.0)
    }
    pub fn fraction_left(&self) -> Option<f64> {
        if self.label_weight > 0 { Some((self.remaining() / self.label_weight as f64).clamp(0.0, 1.0)) } else { None }
    }
    /// "Bambu Lab PLA Basic Jade White".
    pub fn display_name(&self) -> String {
        let mut parts = vec![];
        if let Some(b) = self.brand.as_ref().filter(|s| !s.trim().is_empty()) {
            parts.push(b.clone());
        }
        if !self.material.trim().is_empty() {
            parts.push(self.material.clone());
        }
        if let Some(s) = self.subtype.as_ref().filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case(&self.material)) {
            parts.push(s.clone());
        }
        if let Some(c) = self.color_name.as_ref().filter(|s| !s.trim().is_empty()) {
            parts.push(c.clone());
        }
        parts.join(" ")
    }
    /// Hex colours (RRGGBB) for a swatch, main colour first.
    pub fn colors(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        if let Some(c) = self.rgba.as_ref().filter(|c| c.len() >= 6 && c.is_char_boundary(6)) {
            out.push(c[..6].to_string());
        }
        for c in self.extra_colors.as_deref().unwrap_or("").split(',').map(|c| c.trim().trim_start_matches('#')) {
            if c.len() >= 6 && c.is_char_boundary(6) && !out.iter().any(|o| o.eq_ignore_ascii_case(&c[..6])) {
                out.push(c[..6].to_string());
            }
        }
        out
    }
}

/// Which printer and slot a spool is in.
#[derive(Clone, Debug, Default)]
pub struct InventoryAssignment {
    pub spool_id: i64,
    pub printer_id: i64,
    pub printer_name: Option<String>,
    pub ams_id: i64,
    pub tray_id: i64,
}

/// Bambuddy's spool inventory in the mode Bambuddy runs it (its own, or passed on to Spoolman).
#[derive(Clone)]
pub struct Inventory {
    pub api: Api,
    pub via_spoolman: bool,
}

impl Inventory {
    fn base(&self) -> &'static str {
        if self.via_spoolman { "spoolman/inventory" } else { "inventory" }
    }
    pub async fn spools(&self, include_archived: bool) -> Result<Vec<InventorySpool>, ApiError> {
        let query = if include_archived { vec![("include_archived", "true".to_string())] } else { vec![] };
        Ok(list(&self.api.get(&format!("{}/spools", self.base()), &query).await?, InventorySpool::from))
    }
    pub async fn spool(&self, id: i64) -> Result<InventorySpool, ApiError> {
        Ok(InventorySpool::from(&self.api.get(&format!("{}/spools/{id}", self.base()), &[]).await?))
    }
    pub async fn create(&self, body: Value) -> Result<InventorySpool, ApiError> {
        Ok(InventorySpool::from(&self.api.post(&format!("{}/spools", self.base()), &[], body).await?))
    }
    pub async fn update(&self, id: i64, body: Value) -> Result<(), ApiError> {
        self.api.send("PATCH", &format!("{}/spools/{id}", self.base()), &[], Some(body)).await.map(|_| ())
    }
    pub async fn archive(&self, id: i64) -> Result<(), ApiError> {
        self.api.action(&format!("{}/spools/{id}/archive", self.base()), &[]).await.map(|_| ())
    }
    pub async fn restore(&self, id: i64) -> Result<(), ApiError> {
        self.api.action(&format!("{}/spools/{id}/restore", self.base()), &[]).await.map(|_| ())
    }
    pub async fn delete(&self, id: i64) -> Result<(), ApiError> {
        self.api.delete(&format!("{}/spools/{id}", self.base()), &[]).await.map(|_| ())
    }
    /// Weigh-in: `gross` is spool and filament together on a scale.
    pub async fn weigh_in(&self, spool: &InventorySpool, gross: f64) -> Result<(), ApiError> {
        if self.via_spoolman {
            self.api.send("PATCH", &format!("{}/spools/{}/weight", self.base(), spool.id), &[], Some(json!({"weight_grams": gross}))).await.map(|_| ())
        } else {
            self.api.post("spoolbuddy/scale/update-spool-weight", &[], json!({"spool_id": spool.id, "weight_grams": gross.max(0.0)})).await.map(|_| ())
        }
    }
    /// Sets what's left to `grams` (Bambuddy stores it as the amount used).
    pub async fn set_remaining(&self, spool: &InventorySpool, grams: f64) -> Result<(), ApiError> {
        let left = grams.clamp(0.0, spool.label_weight as f64);
        self.update(spool.id, json!({"weight_used": spool.label_weight as f64 - left})).await
    }
    /// Which spool is in which slot of `printer`, as ((ams, tray), spool id).
    pub async fn assignments(&self, printer: i64) -> Result<Vec<((i64, i64), i64)>, ApiError> {
        if self.via_spoolman {
            Ok(self.api.slot_assignments(Some(printer)).await?.into_iter().map(|a| ((a.ams_id, a.tray_id), a.spoolman_spool_id)).collect())
        } else {
            let v = self.api.get("inventory/assignments", &[("printer_id", printer.to_string())]).await?;
            Ok(list(&v, |a| ((a.id("ams_id", 0), a.id("tray_id", 0)), a.id("spool_id", 0))))
        }
    }
    pub async fn assign(&self, spool: i64, printer: i64, ams: i64, tray: i64) -> Result<(), ApiError> {
        if self.via_spoolman {
            self.api.assign_slot(spool, printer, ams, tray).await
        } else {
            self.api.post("inventory/assignments", &[], json!({"spool_id": spool, "printer_id": printer, "ams_id": ams, "tray_id": tray})).await.map(|_| ())
        }
    }
    pub async fn unassign(&self, spool: i64, printer: i64, ams: i64, tray: i64) -> Result<(), ApiError> {
        if self.via_spoolman {
            self.api.unassign_slot(spool).await
        } else {
            self.api.delete(&format!("inventory/assignments/{printer}/{ams}/{tray}"), &[]).await.map(|_| ())
        }
    }
    /// The printer and slot a spool is in, if any.
    pub async fn slot_of(&self, spool: i64) -> Result<Option<InventoryAssignment>, ApiError> {
        if self.via_spoolman {
            let all: Vec<SlotAssignment> = self.api.slot_assignments(None).await?;
            Ok(all.into_iter().find(|a| a.spoolman_spool_id == spool).map(|a| InventoryAssignment { spool_id: spool, printer_id: a.printer_id, printer_name: a.printer_name, ams_id: a.ams_id, tray_id: a.tray_id }))
        } else {
            let v = self.api.get("inventory/assignments", &[]).await?;
            Ok(v.items().iter().find(|a| a.id("spool_id", 0) == spool).map(|a| InventoryAssignment {
                spool_id: spool,
                printer_id: a.id("printer_id", 0),
                printer_name: a.s("printer_name"),
                ams_id: a.id("ams_id", 0),
                tray_id: a.id("tray_id", 0),
            }))
        }
    }
}

impl Api {
    // ---- print history
    pub async fn update_archive(&self, id: i64, notes: &str, tags: &[String]) -> Result<Archive, ApiError> {
        let body = json!({"notes": opt_str(notes), "tags": opt_str(&tags.join(","))});
        Ok(Archive::from(&self.send("PATCH", &format!("archives/{id}"), &[], Some(body)).await?))
    }
    pub async fn toggle_favorite(&self, id: i64) -> Result<Archive, ApiError> {
        Ok(Archive::from(&self.action(&format!("archives/{id}/favorite"), &[]).await?))
    }
    /// Tags used on prints, with how many carry each.
    pub async fn archive_tags(&self) -> Result<Vec<(String, i64)>, ApiError> {
        Ok(list(&self.get("archives/tags", &[]).await?, |t| (t.sd("name"), t.id("count", 0))))
    }
    /// (related queue items, currently printing)
    pub async fn archive_delete_impact(&self, id: i64) -> Result<(i64, i64), ApiError> {
        let v = self.get(&format!("archives/{id}/delete-impact"), &[]).await?;
        Ok((v.id("related_queue_items", 0), v.id("currently_printing", 0)))
    }
    pub async fn delete_archive(&self, id: i64, purge_stats: bool) -> Result<(), ApiError> {
        self.delete(&format!("archives/{id}"), &[("purge_stats", purge_stats.to_string())]).await.map(|_| ())
    }
    /// "good", "reject" or None to clear; with failure reason and notes saved in the same request.
    pub async fn set_verdict(&self, id: i64, verdict: Option<&str>, failure_reason: Option<&str>, notes: Option<&str>) -> Result<Archive, ApiError> {
        let mut body = serde_json::Map::new();
        body.insert("user_verdict".into(), verdict.map(|v| Value::String(v.into())).unwrap_or(Value::Null));
        if verdict.is_some() {
            body.insert("user_verdict_source".into(), "dialog".into());
        }
        if let Some(r) = failure_reason {
            body.insert("failure_reason".into(), opt_str(r));
        }
        if let Some(n) = notes {
            body.insert("notes".into(), opt_str(n));
        }
        Ok(Archive::from(&self.send("PATCH", &format!("archives/{id}"), &[], Some(Value::Object(body))).await?))
    }
    pub async fn upload_archive_photo(&self, id: i64, name: &str, data: Vec<u8>, mime: &str) -> Result<Vec<String>, ApiError> {
        let v = self.upload(&format!("archives/{id}/photos"), &[], name, data, mime).await?;
        Ok(v.a("photos").iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
    }
    pub async fn delete_archive_photo(&self, id: i64, filename: &str) -> Result<(), ApiError> {
        self.delete_at(self.archive_photo_url(id, filename)).await
    }
    pub fn archive_photo_url(&self, id: i64, filename: &str) -> url::Url {
        let mut u = self.url(&format!("archives/{id}/photos"), &[]);
        if let Ok(mut s) = u.path_segments_mut() {
            s.push(filename);
        }
        u
    }
    pub async fn set_archive_link(&self, id: i64, link: &str) -> Result<Archive, ApiError> {
        Ok(Archive::from(&self.send("PATCH", &format!("archives/{id}"), &[], Some(json!({"external_url": opt_str(link)}))).await?))
    }
    pub async fn set_library_link(&self, id: i64, link: &str) -> Result<LibraryFile, ApiError> {
        Ok(LibraryFile::from(&self.send("PUT", &format!("library/files/{id}"), &[], Some(json!({"external_url": link.trim()}))).await?))
    }

    // ---- spool usage
    pub async fn spool_usage(&self, spool: i64, via_spoolman: bool) -> Result<Vec<SpoolUsage>, ApiError> {
        let path = if via_spoolman { format!("spoolman/inventory/spools/{spool}/usage") } else { format!("inventory/spools/{spool}/usage") };
        Ok(list(&self.get(&path, &[("limit", "100".into())]).await?, |u| SpoolUsage {
            id: u.id("id", 0),
            print_name: u.s("print_name"),
            weight_used: u.fd("weight_used", 0.0),
            percent_used: u.id("percent_used", 0),
            status: u.sd("status"),
            cost: u.f("cost"),
            created_at: u.s("created_at"),
        }))
    }

    // ---- scheduled drying
    pub async fn scheduled_dryings(&self, printer: i64) -> Result<Vec<ScheduledDrying>, ApiError> {
        Ok(list(&self.get("scheduled-dryings", &[("printer_id", printer.to_string())]).await?, |d| ScheduledDrying {
            id: d.id("id", 0),
            printer_id: d.id("printer_id", 0),
            ams_id: d.id("ams_id", 0),
            temp: d.id("temp", 0),
            duration_hours: d.id("duration_hours", 0),
            filament: d.sd("filament"),
            start_after: d.s("start_after"),
            status: d.sd("status"),
            waiting_reason: d.s("waiting_reason"),
            error_message: d.s("error_message"),
        }))
    }
    /// Has Bambuddy start drying at `start_after_utc` ("2026-11-21T22:00:00", UTC without a zone).
    #[allow(clippy::too_many_arguments)]
    pub async fn schedule_drying(&self, printer: i64, ams: i64, temp: i64, hours: i64, filament: &str, rotate: bool, start_after_utc: &str) -> Result<(), ApiError> {
        let f: String = filament.chars().take(50).collect();
        self.post("scheduled-dryings", &[], json!({"printer_id": printer, "ams_id": ams, "temp": temp, "duration_hours": hours, "filament": f, "rotate_tray": rotate, "start_after": start_after_utc})).await.map(|_| ())
    }
    pub async fn cancel_scheduled_drying(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("scheduled-dryings/{id}"), &[]).await.map(|_| ())
    }

    // ---- review queue
    pub async fn pending_uploads(&self) -> Result<Vec<PendingUpload>, ApiError> {
        Ok(list(&self.get("pending-uploads/", &[]).await?, |p| PendingUpload {
            id: p.id("id", 0),
            filename: p.sd("filename"),
            display_name: p.sd("display_name"),
            file_size: p.id("file_size", 0),
            source_ip: p.s("source_ip"),
            uploaded_at: p.s("uploaded_at"),
        }))
    }
    pub async fn approve_upload(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("pending-uploads/{id}/archive"), &[]).await.map(|_| ())
    }
    pub async fn discard_upload(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("pending-uploads/{id}"), &[]).await.map(|_| ())
    }

    // ---- library folders and trash
    pub async fn library_folders(&self) -> Result<Vec<LibraryFolder>, ApiError> {
        Ok(list(&self.get("library/folders/", &[]).await?, LibraryFolder::from))
    }
    pub async fn create_folder(&self, name: &str, parent: Option<i64>) -> Result<(), ApiError> {
        self.post("library/folders/", &[], json!({"name": name.trim(), "parent_id": parent})).await.map(|_| ())
    }
    pub async fn rename_folder(&self, id: i64, name: &str) -> Result<(), ApiError> {
        self.send("PUT", &format!("library/folders/{id}"), &[], Some(json!({"name": name.trim()}))).await.map(|_| ())
    }
    pub async fn delete_folder(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("library/folders/{id}"), &[]).await.map(|_| ())
    }
    pub async fn rename_library_file(&self, id: i64, name: &str) -> Result<(), ApiError> {
        self.send("PUT", &format!("library/files/{id}"), &[], Some(json!({"filename": name.trim()}))).await.map(|_| ())
    }
    /// Moves a file into `folder` (None: the top). A move Bambuddy skipped comes back as a message.
    pub async fn move_library_file(&self, id: i64, folder: Option<i64>) -> Result<Option<String>, ApiError> {
        let v = self.post("library/files/move", &[], json!({"file_ids": [id], "folder_id": folder})).await?;
        if v.id("moved", 0) == 0 && v.id("skipped", 0) > 0 {
            let reason = v.a("skipped_reasons").first().and_then(|r| r.s("reason")).unwrap_or_else(|| "skipped".into());
            return Ok(Some(reason));
        }
        Ok(None)
    }
    pub async fn trash_library_file(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("library/files/{id}"), &[]).await.map(|_| ())
    }
    /// (items, retention days)
    pub async fn library_trash(&self) -> Result<(Vec<TrashedFile>, i64), ApiError> {
        let v = self.get("library/trash", &[("limit", "500".into())]).await?;
        Ok((
            list(&v["items"], |f| TrashedFile { id: f.id("id", 0), filename: f.sd("filename"), file_size: f.id("file_size", 0), folder_name: f.s("folder_name"), deleted_at: f.s("deleted_at"), auto_purge_at: f.s("auto_purge_at") }),
            v.id("retention_days", 0),
        ))
    }
    pub async fn restore_from_trash(&self, id: i64) -> Result<(), ApiError> {
        self.action(&format!("library/trash/{id}/restore"), &[]).await.map(|_| ())
    }
    pub async fn delete_from_trash(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("library/trash/{id}"), &[]).await.map(|_| ())
    }
    pub async fn empty_trash(&self) -> Result<(), ApiError> {
        self.delete("library/trash", &[]).await.map(|_| ())
    }

    // ---- projects
    pub async fn projects(&self) -> Result<Vec<ProjectBrief>, ApiError> {
        Ok(list(&self.get("projects/", &[]).await?, |p| ProjectBrief {
            id: p.id("id", 0),
            name: p.sd("name"),
            description: p.s("description"),
            color: p.s("color"),
            status: p.s("status").unwrap_or_else(|| "active".into()),
            target_count: p.i("target_count"),
            target_parts_count: p.i("target_parts_count"),
            due_date: p.s("due_date"),
            priority: p.s("priority").unwrap_or_else(|| "normal".into()),
            archive_count: p.id("archive_count", 0),
            completed_count: p.id("completed_count", 0),
            failed_count: p.id("failed_count", 0),
            queue_count: p.id("queue_count", 0),
            progress_percent: p.f("progress_percent"),
            parent_id: p.i("parent_id"),
            child_count: p.id("child_count", 0),
            cover_image_filename: p.s("cover_image_filename"),
            thumb_archive: p.a("archives").iter().find(|a| a.s("thumbnail_path").is_some()).and_then(|a| a.i("id")),
        }))
    }
    pub async fn project(&self, id: i64) -> Result<Project, ApiError> {
        let p = self.get(&format!("projects/{id}"), &[]).await?;
        Ok(Project {
            id: p.id("id", 0),
            name: p.sd("name"),
            description: p.s("description"),
            color: p.s("color"),
            status: p.s("status").unwrap_or_else(|| "active".into()),
            target_count: p.i("target_count"),
            target_parts_count: p.i("target_parts_count"),
            notes: p.s("notes"),
            tags: p.s("tags"),
            due_date: p.s("due_date"),
            priority: p.s("priority").unwrap_or_else(|| "normal".into()),
            budget: p.f("budget"),
            parent_id: p.i("parent_id"),
            parent_name: p.s("parent_name"),
            children: list(&p["children"], |c| ProjectChild {
                id: c.id("id", 0),
                name: c.sd("name"),
                color: c.s("color"),
                status: c.s("status").unwrap_or_else(|| "active".into()),
                progress_percent: c.f("progress_percent"),
                total_archives: c.id("total_archives", 0),
                completed_prints: c.id("completed_prints", 0),
            }),
            stats: p.get("stats").filter(|s| s.is_object()).map(ProjectStats::from),
            rollup_stats: p.get("rollup_stats").filter(|s| s.is_object()).map(ProjectStats::from),
            url: p.s("url"),
            cover_image_filename: p.s("cover_image_filename"),
        })
    }
    pub async fn project_archives(&self, id: i64) -> Result<Vec<Archive>, ApiError> {
        Ok(list(&self.get(&format!("projects/{id}/archives"), &[("limit", "100".into())]).await?, Archive::from))
    }
    pub async fn project_files(&self, id: i64) -> Result<Vec<LibraryFile>, ApiError> {
        Ok(list(&self.get("library/files", &[("project_id", id.to_string()), ("include_root", "false".into())]).await?, LibraryFile::from))
    }
    /// (file id, completed runs)
    pub async fn project_file_progress(&self, id: i64) -> Result<Vec<(i64, i64)>, ApiError> {
        Ok(list(&self.get(&format!("projects/{id}/file-progress"), &[]).await?, |f| (f.id("file_id", 0), f.id("completed_count", 0))))
    }
    pub async fn project_bom(&self, id: i64) -> Result<Vec<BomItem>, ApiError> {
        Ok(list(&self.get(&format!("projects/{id}/bom"), &[]).await?, |b| BomItem {
            id: b.id("id", 0),
            name: b.sd("name"),
            quantity_needed: b.id("quantity_needed", 1),
            quantity_acquired: b.id("quantity_acquired", 0),
            unit_price: b.f("unit_price"),
            sourcing_url: b.s("sourcing_url"),
            archive_name: b.s("archive_name"),
            remarks: b.s("remarks"),
            is_complete: b.bd("is_complete", false),
        }))
    }
    pub async fn project_timeline(&self, id: i64) -> Result<Vec<TimelineEvent>, ApiError> {
        Ok(list(&self.get(&format!("projects/{id}/timeline"), &[]).await?, |e| TimelineEvent { event_type: e.sd("event_type"), timestamp: e.s("timestamp"), title: e.sd("title"), description: e.s("description") }))
    }
    pub fn project_cover_url(&self, id: i64) -> url::Url {
        self.url(&format!("projects/{id}/cover-image"), &[])
    }

    // ---- inventory
    /// The inventory in whichever mode Bambuddy runs it. The mode must be known for sure: when the
    /// settings can't be read this fails rather than guessing. Kept for a minute unless `fresh`.
    pub async fn inventory(&self, fresh: bool) -> Result<Inventory, ApiError> {
        if !fresh {
            if let Some(v) = self.inventory_mode_cached() {
                return Ok(Inventory { api: self.clone(), via_spoolman: v });
            }
        }
        let s = self.settings().await?;
        Ok(Inventory { api: self.clone(), via_spoolman: s.spoolman_enabled })
    }
}

