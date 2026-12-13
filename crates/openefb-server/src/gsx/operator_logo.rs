//! The logo of the fuel operator of GSX.
//!
//! The original connector answers the route of the logo with the picture of
//! the fuel truck of the operator, which the Addon Manager of GSX keeps in
//! its folder of textures.

use std::path::PathBuf;

/// The codes of the textures of the fuel operators.
///
/// The original maps the name of the operator to the name of the file of its
/// picture.
const TEXTURE_CODES: &[(&str, &str)] = &[
    ("AFSN Norway", "AFSN"),
    ("Aviation Fuel Services", "AFS"),
    ("Bharat Petroleum", "BHARAT"),
    ("British Petroleum", "BP"),
    ("CEPSA", "CEPSA"),
    ("CPC Corporation", "CPC"),
    ("CarbOil", "CARBOIL"),
    ("Chevron Corporation", "CHEVRON"),
    ("China Aviation Oil", "CHINA"),
    ("Cornwall Airport Newquay", "Newquay"),
    ("Dalbit Petroleum", "DALBIT"),
    ("EKO Fuel service", "EKO"),
    ("ENI Aviation", "ENI"),
    ("EPPCO", "Eppco"),
    ("Exxon Mobil Corporation", "EXXON"),
    ("FUGO", "FUGO"),
    ("Formosa Petrochemical", "Formosa_Petro"),
    ("GS Caltex", "gs_caltex"),
    ("Gambia International", "GIA"),
    ("Gazprom", "GAZPROM"),
    ("Gothenburg Fueling Company", "GFC"),
    ("HAFCO", "HAFCO"),
    ("Indian Oil Aviation", "INDIAN"),
    ("Japan Airport Refueling Co.", "JAFS"),
    ("JetCentersCo", "JetCentersCo"),
    ("Jetaviation", "JET_AVIATION"),
    ("KREBO", "KREBO"),
    ("Litcargus", "Litcargus"),
    ("London City Airport", "EGLC"),
    ("Lukoil", "LUKOIL_LATIN"),
    ("Lukoil Oil Company", "LUKOIL"),
    ("Menzies", "MENZ"),
    ("Mercury", "MERCURY"),
    ("NESTE My", "NESTE"),
    ("NIOPDC", "NIOPDC"),
    ("North Air", "NORTHAIR"),
    ("OMV Austria", "OMV"),
    ("Orlen Aviation", "ORLEN"),
    ("Paz", "PAZ"),
    ("Pertamina Refueling", "PERTAMINA"),
    ("Petrobras", "BR"),
    ("Petron Aviation", "Petron"),
    ("Q8 Aviation", "Q8Aviation"),
    ("Repsol", "Repsol"),
    ("Rosneft Aviaservice", "ROSNEFT"),
    ("SK Energy", "sk_energy"),
    ("Shell plc", "SHELL"),
    ("Sinopec", "Sinopec"),
    ("Skytanking", "SKYTANKING"),
    ("Swissport", "Swissport"),
    ("Tatneft Aviaservice", "TATNEFT"),
    ("Texaco, Inc.", "TEXACO"),
    ("Total Energies", "TOTAL"),
    ("UkrTatNafta", "UkrTatNafta"),
    ("United Ground Express", "UGE"),
    ("VARO Energy", "VARO"),
    ("Valero", "Valero"),
    ("Vitol Aviation", "Vitol"),
    ("World Fuel Services", "WFS"),
];

/// The folder of the pictures of the fuel trucks of GSX.
fn texture_folder() -> Option<PathBuf> {
    let program_files = std::env::var_os("ProgramFiles(x86)")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map(PathBuf::from)?;
    Some(
        program_files
            .join("Addon Manager")
            .join("texture")
            .join("thumbnails")
            .join("fueltruck"),
    )
}

/// The picture of the fuel operator.
///
/// The original refuses a name that names a path and then looks for the file
/// of the picture of the operator.
pub fn logo(operator: &str) -> Option<Vec<u8>> {
    let requested = operator.trim();
    if requested.is_empty()
        || requested.len() > 160
        || requested.contains(['/', '\\', ':', '\0'])
        || requested == "."
        || requested == ".."
    {
        return None;
    }

    let requested = TEXTURE_CODES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(requested))
        .map(|(_, code)| (*code).to_owned())
        .unwrap_or_else(|| requested.to_owned());

    let folder = texture_folder()?;
    if !folder.is_dir() {
        return None;
    }

    let entries = std::fs::read_dir(&folder).ok()?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
        })
        .collect();
    files.sort();

    let stem_of = |path: &PathBuf| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    };

    if let Some(match_) = files
        .iter()
        .find(|path| stem_of(path).eq_ignore_ascii_case(&requested))
    {
        return std::fs::read(match_).ok();
    }

    let key = operator_key(&requested);
    if key.is_empty() {
        return None;
    }
    let matches: Vec<&PathBuf> = files
        .iter()
        .filter(|path| operator_key(&stem_of(path)) == key)
        .take(2)
        .collect();
    if matches.len() == 1 {
        return std::fs::read(matches[0]).ok();
    }
    None
}

/// The key of an operator.
///
/// The original removes the spaces, the underscores and the dashes of the
/// name of the operator, so that the names match each other.
fn operator_key(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '_' && *character != '-')
        .collect::<String>()
        .to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::operator_key;

    #[test]
    fn reads_the_key_of_an_operator() {
        assert_eq!(operator_key("British Petroleum"), "BRITISHPETROLEUM");
        assert_eq!(operator_key("jet_aviation"), "JETAVIATION");
        assert_eq!(operator_key("EKO Fuel service"), "EKOFUELSERVICE");
    }
}
