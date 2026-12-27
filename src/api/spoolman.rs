// SPDX-License-Identifier: GPL-3.0-only
//! Spoolman's REST API (Spoolman.kt): everything under /api/v1. Spoolman has no login of its own; a
//! reverse proxy may ask for one. Spoolman leaves null fields out, so everything is optional.

use serde_json::{Value, json};

use super::{Api, ApiError, J, JD};

fn list<T>(v: &Value, f: impl Fn(&Value) -> T) -> Vec<T> {
    v.items().iter().map(f).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vendor {
    pub id: i64,
    pub name: String,
    pub empty_spool_weight: Option<f64>,
}

impl Vendor {
    fn from(v: &Value) -> Self {
        Self { id: v.id("id", 0), name: v.sd("name"), empty_spool_weight: v.f("empty_spool_weight") }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filament {
    pub id: i64,
    pub name: Option<String>,
    pub vendor: Option<Vendor>,
    pub material: Option<String>,
    pub color_hex: Option<String>,
    pub multi_color_hexes: Option<String>,
    /// Net filament weight of a full spool, grams.
    pub weight: Option<f64>,
    pub spool_weight: Option<f64>,
    pub density: f64,
    pub diameter: f64,
    pub extruder_temp: Option<i64>,
    pub bed_temp: Option<i64>,
    pub article_number: Option<String>,
}

impl Filament {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            name: v.s("name"),
            vendor: v.get("vendor").filter(|x| x.is_object()).map(Vendor::from),
            material: v.s("material"),
            color_hex: v.s("color_hex"),
            multi_color_hexes: v.s("multi_color_hexes"),
            weight: v.f("weight"),
            spool_weight: v.f("spool_weight"),
            density: v.fd("density", 1.24),
            diameter: v.fd("diameter", 1.75),
            extruder_temp: v.i("settings_extruder_temp"),
            bed_temp: v.i("settings_bed_temp"),
            article_number: v.s("article_number"),
        }
    }
    pub fn display_name(&self) -> String {
        [self.vendor.as_ref().map(|v| v.name.clone()), self.name.clone()].into_iter().flatten().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" ")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spool {
    pub id: i64,
    pub filament: Filament,
    pub remaining_weight: Option<f64>,
    pub initial_weight: Option<f64>,
    pub spool_weight: Option<f64>,
    pub used_weight: f64,
    /// Millimetres.
    pub remaining_length: Option<f64>,
    pub location: Option<String>,
    pub lot_nr: Option<String>,
    pub comment: Option<String>,
    pub archived: bool,
    pub price: Option<f64>,
    pub registered: Option<String>,
    pub first_used: Option<String>,
    pub last_used: Option<String>,
    pub tags: Vec<String>,
}

impl Spool {
    pub fn from(v: &Value) -> Self {
        Self {
            id: v.id("id", 0),
            filament: Filament::from(v.o("filament")),
            remaining_weight: v.f("remaining_weight"),
            initial_weight: v.f("initial_weight"),
            spool_weight: v.f("spool_weight"),
            used_weight: v.fd("used_weight", 0.0),
            remaining_length: v.f("remaining_length"),
            location: v.s("location"),
            lot_nr: v.s("lot_nr"),
            comment: v.s("comment"),
            archived: v.bd("archived", false),
            price: v.f("price"),
            registered: v.s("registered"),
            first_used: v.s("first_used"),
            last_used: v.s("last_used"),
            tags: v.a("tags").iter().filter_map(|t| t.s("uid")).collect(),
        }
    }
    /// Share left, 0..1, when the starting weight is known.
    pub fn fraction_left(&self) -> Option<f64> {
        let start = self.initial_weight.or(self.filament.weight)?;
        let left = self.remaining_weight?;
        if start > 0.0 { Some((left / start).clamp(0.0, 1.0)) } else { None }
    }
    pub fn colors(&self) -> Vec<String> {
        let multi: Vec<String> = self.filament.multi_color_hexes.as_deref().unwrap_or("").split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect();
        if !multi.is_empty() { multi } else { self.filament.color_hex.clone().into_iter().collect() }
    }
    /// Empty-spool weight as Spoolman uses it for weighing: spool, then filament, then vendor.
    pub fn tare(&self) -> Option<f64> {
        self.spool_weight.or(self.filament.spool_weight).or(self.filament.vendor.as_ref().and_then(|v| v.empty_spool_weight))
    }
}

/// One SpoolmanDB entry.
#[derive(Clone, Debug, Default)]
pub struct ExternalFilament {
    pub id: String,
    pub manufacturer: String,
    pub name: String,
    pub material: String,
    pub density: f64,
    pub weight: f64,
    pub spool_weight: Option<f64>,
    pub diameter: f64,
    pub color_hex: Option<String>,
    pub color_hexes: Vec<String>,
    pub extruder_temp: Option<i64>,
    pub bed_temp: Option<i64>,
    pub multi_color_direction: Option<String>,
}

/// What a scanned Spoolman QR label points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpoolCode {
    Spool(i64),
    Filament(i64),
}

impl SpoolCode {
    /// Reads the label formats Spoolman prints: WEB+SPOOLMAN:S-12, or a …/spool/show/12 link.
    pub fn parse(text: &str) -> Option<SpoolCode> {
        let t = text.trim();
        let l = t.to_lowercase();
        if let Some(rest) = l.strip_prefix("web+spoolman:") {
            let (k, n) = rest.split_once('-')?;
            let id: i64 = n.parse().ok()?;
            return match k {
                "s" => Some(SpoolCode::Spool(id)),
                "f" => Some(SpoolCode::Filament(id)),
                _ => None,
            };
        }
        if l.starts_with("http://") || l.starts_with("https://") {
            let parts: Vec<&str> = l.trim_end_matches('/').split('/').collect();
            if parts.len() >= 6 && parts[parts.len() - 2] == "show" {
                let id: i64 = parts[parts.len() - 1].parse().ok()?;
                return match parts[parts.len() - 3] {
                    "spool" => Some(SpoolCode::Spool(id)),
                    "filament" => Some(SpoolCode::Filament(id)),
                    _ => None,
                };
            }
        }
        None
    }
}

/// Spoolman won't delete a filament that spools still use. The count, when known.
#[derive(Debug)]
pub struct FilamentInUse(pub Option<i64>);
impl std::fmt::Display for FilamentInUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("filament in use")
    }
}
impl std::error::Error for FilamentInUse {}

impl Api {
    /// Spoolman's version.
    pub async fn spoolman_info(&self) -> Result<String, ApiError> {
        let v = self.get("info", &[]).await?;
        if !v.is_object() || v.get("version").is_none() {
            return Err(ApiError::NotThisServer(true));
        }
        Ok(v.sd("version"))
    }
    /// A page of spools and the total count.
    #[allow(clippy::too_many_arguments)]
    pub async fn spools(&self, offset: i64, limit: i64, sort: &str, archived: bool, material: Option<&str>, location: Option<&str>, name: Option<&str>) -> Result<(Vec<Spool>, i64), ApiError> {
        let mut query = vec![("offset", offset.to_string()), ("limit", limit.to_string()), ("sort", sort.to_string())];
        if archived {
            query.push(("allow_archived", "true".into()));
        }
        if let Some(m) = material {
            query.push(("filament.material", format!("\"{m}\"")));
        }
        if let Some(l) = location {
            query.push(("location", format!("\"{l}\"")));
        }
        if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
            query.push(("filament.name", n.to_string()));
        }
        let (v, total) = self.get_page("spool", &query).await?;
        if !v.is_array() {
            return Err(ApiError::NotThisServer(true));
        }
        let list = list(&v, Spool::from);
        let total = total.unwrap_or(offset + list.len() as i64);
        Ok((list, total))
    }
    pub async fn spool(&self, id: i64) -> Result<Spool, ApiError> {
        Ok(Spool::from(&self.get(&format!("spool/{id}"), &[]).await?))
    }
    /// "Uses" `grams` of filament (negative gives it back). Behind a confirmation in the UI.
    pub async fn use_filament(&self, id: i64, grams: f64) -> Result<Spool, ApiError> {
        Ok(Spool::from(&self.send("PUT", &format!("spool/{id}/use"), &[], Some(json!({"use_weight": grams}))).await?))
    }
    /// Sets what's left from the gross weight on the scale.
    pub async fn measure(&self, id: i64, gross: f64) -> Result<Spool, ApiError> {
        Ok(Spool::from(&self.send("PUT", &format!("spool/{id}/measure"), &[], Some(json!({"weight": gross}))).await?))
    }
    pub async fn update_spool(&self, id: i64, body: Value) -> Result<Spool, ApiError> {
        Ok(Spool::from(&self.send("PATCH", &format!("spool/{id}"), &[], Some(body)).await?))
    }
    pub async fn create_spool(&self, body: Value) -> Result<Spool, ApiError> {
        Ok(Spool::from(&self.post("spool", &[], body).await?))
    }
    pub async fn delete_spool(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("spool/{id}"), &[]).await.map(|_| ())
    }
    pub async fn spool_count(&self, filament: i64) -> Result<i64, ApiError> {
        let (_, total) = self.get_page("spool", &[("filament.id", filament.to_string()), ("allow_archived", "true".into()), ("limit", "1".into())]).await?;
        Ok(total.unwrap_or(0))
    }
    /// Deletes the filament type; refused while spools still use it (anyhow-wrapped FilamentInUse).
    pub async fn delete_filament(&self, id: i64) -> anyhow::Result<()> {
        match self.delete(&format!("filament/{id}"), &[]).await {
            Ok(_) => Ok(()),
            // (A 403 in Spoolman's own words. Without them something in front of it refused.)
            Err(ApiError::Status(409, _) | ApiError::SpoolmanRefused(403, true)) => Err(anyhow::Error::new(FilamentInUse(self.spool_count(id).await.ok()))),
            Err(e) => Err(anyhow::Error::new(e)),
        }
    }
    pub async fn delete_vendor(&self, id: i64) -> Result<(), ApiError> {
        self.delete(&format!("vendor/{id}"), &[]).await.map(|_| ())
    }
    pub async fn filaments(&self) -> Result<Vec<Filament>, ApiError> {
        Ok(list(&self.get("filament", &[("sort", "vendor.name:asc,name:asc".into())]).await?, Filament::from))
    }
    pub async fn create_filament(&self, body: Value) -> Result<Filament, ApiError> {
        Ok(Filament::from(&self.post("filament", &[], body).await?))
    }
    pub async fn vendors(&self) -> Result<Vec<Vendor>, ApiError> {
        Ok(list(&self.get("vendor", &[("sort", "name:asc".into())]).await?, Vendor::from))
    }
    pub async fn create_vendor(&self, body: Value) -> Result<Vendor, ApiError> {
        Ok(Vendor::from(&self.post("vendor", &[], body).await?))
    }
    pub async fn materials(&self) -> Result<Vec<String>, ApiError> {
        Ok(self.get("material", &[]).await?.items().iter().filter_map(|m| m.as_str().map(str::to_string)).collect())
    }
    pub async fn locations(&self) -> Result<Vec<String>, ApiError> {
        Ok(self.get("location", &[]).await?.items().iter().filter_map(|m| m.as_str().map(str::to_string)).collect())
    }
    pub async fn search_catalogue(&self, query: &str) -> Result<Vec<ExternalFilament>, ApiError> {
        let (v, _) = self.get_page("external/filament/search", &[("query", query.to_string()), ("limit", "30".into())]).await?;
        Ok(list(&v, |e| ExternalFilament {
            id: e.sd("id"),
            manufacturer: e.sd("manufacturer"),
            name: e.sd("name"),
            material: e.sd("material"),
            density: e.fd("density", 1.24),
            weight: e.fd("weight", 1000.0),
            spool_weight: e.f("spool_weight"),
            diameter: e.fd("diameter", 1.75),
            color_hex: e.s("color_hex"),
            color_hexes: e.a("color_hexes").iter().filter_map(|c| c.as_str().map(str::to_string)).collect(),
            extruder_temp: e.i("extruder_temp"),
            bed_temp: e.i("bed_temp"),
            multi_color_direction: e.s("multi_color_direction"),
        }))
    }
    /// Makes sure SpoolmanDB entry `e` exists as a filament here (adding its vendor if needed).
    pub async fn import_filament(&self, e: &ExternalFilament) -> Result<Filament, ApiError> {
        let existing = self.get("filament", &[("external_id", format!("\"{}\"", e.id))]).await?;
        if let Some(f) = existing.items().first() {
            return Ok(Filament::from(f));
        }
        let by_ext = self.get("vendor", &[("external_id", format!("\"{}\"", e.manufacturer))]).await?;
        let vendor = match by_ext.items().first() {
            Some(v) => Vendor::from(v),
            None => match self.vendors().await?.into_iter().find(|v| v.name.eq_ignore_ascii_case(&e.manufacturer)) {
                Some(v) => v,
                None => {
                    let mut b = json!({"name": e.manufacturer.chars().take(64).collect::<String>(), "external_id": e.manufacturer});
                    if let Some(w) = e.spool_weight {
                        b["empty_spool_weight"] = json!(w);
                    }
                    self.create_vendor(b).await?
                }
            },
        };
        let mut b = json!({
            "name": e.name.chars().take(64).collect::<String>(),
            "vendor_id": vendor.id,
            "material": e.material,
            "density": e.density,
            "diameter": e.diameter,
            "weight": e.weight,
            "external_id": e.id,
        });
        if let Some(w) = e.spool_weight {
            b["spool_weight"] = json!(w);
        }
        if let Some(t) = e.extruder_temp {
            b["settings_extruder_temp"] = json!(t);
        }
        if let Some(t) = e.bed_temp {
            b["settings_bed_temp"] = json!(t);
        }
        let multi: Vec<String> = e.color_hexes.iter().filter(|c| !c.trim().is_empty()).cloned().collect();
        if multi.len() >= 2 {
            b["multi_color_hexes"] = json!(multi.iter().map(|c| c.trim_start_matches('#')).collect::<Vec<_>>().join(","));
            b["multi_color_direction"] = json!(e.multi_color_direction.clone().unwrap_or_else(|| "coaxial".into()));
        } else if let Some(c) = e.color_hex.clone().or(multi.first().cloned()) {
            b["color_hex"] = json!(c.trim_start_matches('#'));
        }
        self.create_filament(b).await
    }
}

#[cfg(test)]
mod tests {
    use super::SpoolCode;

    #[test]
    fn labels() {
        assert_eq!(SpoolCode::parse("WEB+SPOOLMAN:S-12"), Some(SpoolCode::Spool(12)));
        assert_eq!(SpoolCode::parse("web+spoolman:f-3"), Some(SpoolCode::Filament(3)));
        assert_eq!(SpoolCode::parse("https://spoolman.lan/spool/show/7"), Some(SpoolCode::Spool(7)));
        assert_eq!(SpoolCode::parse("https://x/y/filament/show/9/"), Some(SpoolCode::Filament(9)));
        assert_eq!(SpoolCode::parse("hello"), None);
    }
}
