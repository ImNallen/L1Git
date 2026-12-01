use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct InstalledFont {
    family: String,
    monospaced: bool,
}

/// One entry per family, A to Z. A family is monospaced only when every face
/// is. Names starting with "." are the system's private fonts.
fn families<'a>(faces: impl IntoIterator<Item = (&'a str, bool)>) -> Vec<InstalledFont> {
    let mut found = BTreeMap::<&str, bool>::new();
    for (family, monospaced) in faces {
        let family = family.trim();
        if family.is_empty() || family.starts_with('.') {
            continue;
        }
        *found.entry(family).or_insert(true) &= monospaced;
    }
    let mut fonts: Vec<_> = found
        .into_iter()
        .map(|(family, monospaced)| InstalledFont {
            family: family.to_owned(),
            monospaced,
        })
        .collect();
    fonts.sort_by_cached_key(|font| (font.family.to_lowercase(), font.family.clone()));
    fonts
}

#[tauri::command]
pub async fn installed_fonts() -> Result<Vec<InstalledFont>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut database = fontdb::Database::new();
        database.load_system_fonts();
        families(database.faces().filter_map(|face| {
            let (family, _) = face.families.first()?;
            Some((family.as_str(), face.monospaced))
        }))
    })
    .await
    .map_err(|_| "Could not list the installed fonts.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font(family: &str, monospaced: bool) -> InstalledFont {
        InstalledFont {
            family: family.into(),
            monospaced,
        }
    }

    #[test]
    fn families_are_deduplicated_sorted_and_hide_private_fonts() {
        let faces = [
            ("Menlo", true),
            ("avenir", false),
            (".SF NS", false),
            ("Menlo", true),
            ("Fira Code", true),
            ("Fira Code", false),
            ("Avenir Next", false),
            ("  ", false),
        ];
        assert_eq!(
            families(faces),
            vec![
                font("avenir", false),
                font("Avenir Next", false),
                font("Fira Code", false),
                font("Menlo", true),
            ]
        );
    }
}
