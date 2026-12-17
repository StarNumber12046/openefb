//! The CDU of the PMDG aircraft.
//!
//! The original connector does not speak a tool of FS Actions to the PMDG
//! aircraft. It drives the CDU of the aircraft itself: it reads the screen
//! of the CDU over the client data of the simulator and it presses the keys
//! of the CDU with the events of the connector.
//!
//! The port keeps the same protocol:
//!
//! - the screen of the right CDU of the PMDG 737 lives in the area of client
//!   data `PMDG_NG3_CDU_1` and holds fourteen lines of twenty-four glyphs,
//! - the unit of the weight of the aircraft lives in the area of client data
//!   `PMDG_NG3_Data` of the PMDG 737 and in `PMDG_777X_Data` of the PMDG 777,
//! - every key of the CDU is an event of the simulator, which the connector
//!   maps to the name `#<number>` and sends with the group of the events of
//!   the aircraft.
//!
//! The source is the decompiled `Program.cs` and `WebServer.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::Arc;

use crate::aircraft_ops::AircraftOps;

/// The route of the fuel of the PMDG 737.
pub const PMDG_737_ROUTE: &str = "pmdg_737";

/// The route of the fuel of the PMDG 777.
pub const PMDG_777_ROUTE: &str = "pmdg_777";

/// The name that the original gives the PMDG 737.
pub const PMDG_737_DISPLAY_NAME: &str = "PMDG 737";

/// The name that the original gives the PMDG 777.
pub const PMDG_777_DISPLAY_NAME: &str = "PMDG 777";

/// The name of the file of the options of the PMDG 737.
pub const PMDG_737_OPTIONS_FILE: &str = "737_Options.ini";

/// The name of the file of the options of the PMDG 777.
pub const PMDG_777_OPTIONS_FILE: &str = "777_Options.ini";

/// The number of the lines of the screen of the CDU.
const SCREEN_LINES: usize = 14;

/// The number of the glyphs in one line of the screen of the CDU.
const SCREEN_COLUMNS: usize = 24;

/// The offset of the byte that tells whether the CDU has power.
const POWERED_OFFSET: usize = 1008;

/// The size of the screen of the CDU of the PMDG aircraft in bytes.
pub const CDU_SCREEN_SIZE: u32 = 1009;

/// The name of the area of client data that holds the screen of the CDU.
pub const SCREEN_AREA_NAME: &str = "PMDG_NG3_CDU_1";

/// The id of the area of client data that holds the screen of the CDU.
pub const SCREEN_AREA_ID: u32 = 1_313_289_014;

/// The id of the definition that holds the screen of the CDU.
pub const SCREEN_DEFINITION_ID: u32 = 1_313_289_017;

/// The name of the area of client data that holds the unit of the weight of
/// the PMDG 737.
pub const NG3_DATA_NAME: &str = "PMDG_NG3_Data";

/// The id of the area of client data that holds the unit of the weight of
/// the PMDG 737.
pub const NG3_DATA_ID: u32 = 1_313_289_009;

/// The id of the definition that holds the unit of the weight of the PMDG
/// 737.
pub const NG3_WEIGHT_DEFINITION: u32 = 1_313_289_010;

/// The offset of the unit of the weight of the PMDG 737 in its area.
pub const NG3_WEIGHT_UNIT_OFFSET: u32 = 654;

/// The size of the unit of the weight of the PMDG 737 in bytes.
pub const NG3_WEIGHT_UNIT_SIZE: u32 = 3;

/// The request that asks the PMDG 737 for the unit of its weight.
pub const NG3_WEIGHT_UNIT_REQUEST: u32 = 1_313_289_025;

/// The name of the area of client data that holds the unit of the weight of
/// the PMDG 777.
pub const X777_DATA_NAME: &str = "PMDG_777X_Data";

/// The id of the area of client data that holds the unit of the weight of
/// the PMDG 777.
pub const X777_DATA_ID: u32 = 1_347_241_031;

/// The id of the definition that holds the unit of the weight of the PMDG
/// 777.
pub const X777_WEIGHT_DEFINITION: u32 = 1_347_241_032;

/// The offset of the unit of the weight of the PMDG 777 in its area.
pub const X777_WEIGHT_UNIT_OFFSET: u32 = 543;

/// The size of the unit of the weight of the PMDG 777 in bytes.
pub const X777_WEIGHT_UNIT_SIZE: u32 = 1;

/// The request that asks the PMDG 777 for the unit of its weight.
pub const X777_WEIGHT_UNIT_REQUEST: u32 = 1_347_241_040;

/// The group of the events of the PMDG aircraft.
///
/// The original sends the keys of the CDU of the PMDG 777 with this group as
/// well, although it adds them to the group of the PMDG 777.
pub const PMDG_NG3_EVENT_GROUP: u32 = 1;

/// The group of the events of the PMDG 777.
pub const PMDG_777_EVENT_GROUP: u32 = 2;

/// The flag that makes the group of an event a priority.
pub const EVENT_FLAG_GROUPID_IS_PRIORITY: u32 = 1;

/// The parameter that presses a key of the CDU.
pub const CDU_KEY_PRESS: u32 = 536_870_912;

/// The parameter that releases a key of the CDU.
pub const CDU_KEY_RELEASE: u32 = 131_072;

/// The number of pounds in one kilogram.
pub const POUNDS_PER_KILOGRAM: f64 = 2.204_622_621_85;

/// The timeout of a read of the screen of the CDU.
pub const SCREEN_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// The time that the session waits for the screen of the CDU.
const SCREEN_WAIT_TIMEOUT_MS: u64 = 5_000;

/// The time that the session waits for the menu of the CDU.
const MENU_WAIT_TIMEOUT_MS: u64 = 2_000;

/// The delay between two attempts to read the screen of the CDU.
const SCREEN_POLL_INTERVAL_MS: u64 = 100;

/// The time that the session waits for the unit of the weight of the
/// aircraft.
pub const WEIGHT_UNIT_TIMEOUT_MS: u64 = 1_500;

/// The delay between the press and the release of a key of the CDU.
pub const KEY_RELEASE_DELAY_MS: u64 = 50;

/// The message that the original answers when the CDU of the PMDG 737 does
/// not report its screen.
pub const CDU_READBACK_REQUIRED: &str = "PMDG 737 FO CDU readback is required. Enable EnableCDUBroadcast.1=1 under [SDK] in the active PMDG options INI file, then reload/restart the aircraft. If already enabled, check CDU power and the simulator connection.";

/// The message that the original answers when the unit of the weight of the
/// PMDG 737 does not arrive.
pub const PMDG_737_UNITS_UNKNOWN: &str = "PMDG 737 CDU units could not be detected. Select the aircraft's actual KG/LBS units before ordering; no fuel entry was sent.";

/// The message that the original answers when the unit of the weight of the
/// PMDG 737 does not arrive and the order asks for the zero fuel weight.
pub const PMDG_737_ZFW_UNITS_UNKNOWN: &str = "PMDG 737 CDU units could not be detected. Select the aircraft's actual KG/LBS units before ordering; no ZFW entry was sent.";

/// The keys of the CDU of the PMDG aircraft.
///
/// The original keeps the keys of the CDU of the PMDG 737 and of the PMDG
/// 777 in one enumeration and maps every one of them to the number of the
/// event of the simulator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmdgCduKey {
    /// The key that opens the menu.
    Menu,
    /// The second physical position of the key that opens the menu.
    MenuFans2B,
    /// The first key of the left column.
    L1,
    /// The second key of the left column.
    L2,
    /// The third key of the left column.
    L3,
    /// The fourth key of the left column.
    L4,
    /// The fifth key of the left column.
    L5,
    /// The sixth key of the left column.
    L6,
    /// The first key of the right column.
    R1,
    /// The second key of the right column.
    R2,
    /// The third key of the right column.
    R3,
    /// The fourth key of the right column.
    R4,
    /// The fifth key of the right column.
    R5,
    /// The sixth key of the right column.
    R6,
    /// A digit of the keyboard.
    Digit(u8),
    /// The key of the point.
    Dot,
    /// The key that clears the scratchpad.
    Clear,
    /// The key that shows the next page.
    NextPage,
}

impl PmdgCduKey {
    /// The number of the event of the simulator that belongs to the key.
    ///
    /// The original maps every key of the CDU to the name `#<number>`, so the
    /// port sends the same names. The centre CDU of the PMDG 777 only has the
    /// keys that the original maps.
    pub fn simulator_event(self, route: &str) -> Option<u32> {
        if route == PMDG_777_ROUTE {
            return match self {
                Self::Menu => Some(70_307),
                Self::L1 => Some(70_285),
                Self::R6 => Some(70_296),
                Self::Clear => Some(70_352),
                Self::Digit(digit) => match digit {
                    0 => Some(70_321),
                    1..=9 => Some(70_310 + u32::from(digit)),
                    _ => None,
                },
                _ => None,
            };
        }
        match self {
            Self::Menu => Some(70_255),
            Self::MenuFans2B => Some(70_261),
            Self::L1 => Some(70_238),
            Self::L2 => Some(70_239),
            Self::L3 => Some(70_240),
            Self::L4 => Some(70_241),
            Self::L5 => Some(70_242),
            Self::L6 => Some(70_243),
            Self::R1 => Some(70_244),
            Self::R2 => Some(70_245),
            Self::R3 => Some(70_246),
            Self::R4 => Some(70_247),
            Self::R5 => Some(70_248),
            Self::R6 => Some(70_249),
            Self::Dot => Some(70_274),
            Self::Clear => Some(70_306),
            Self::NextPage => Some(70_264),
            Self::Digit(digit) => match digit {
                0 => Some(70_275),
                1..=9 => Some(70_264 + u32::from(digit)),
                _ => None,
            },
        }
    }

    /// The group of the notification that holds the key.
    ///
    /// The original adds the keys of the CDU of the PMDG 777 to the group of
    /// the PMDG 777, although it sends them with the group of the PMDG 737.
    pub fn notification_group(self, route: &str) -> u32 {
        if route == PMDG_777_ROUTE {
            PMDG_777_EVENT_GROUP
        } else {
            PMDG_NG3_EVENT_GROUP
        }
    }
}

/// The screen of the CDU of the PMDG aircraft.
///
/// The original reads fourteen lines of twenty-four glyphs. The thirteenth
/// line is the scratchpad of the CDU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmdgCduScreen {
    /// Whether the CDU has power.
    pub powered: bool,
    /// The fourteen lines of the screen.
    pub lines: Vec<String>,
}

impl PmdgCduScreen {
    /// The whole text of the screen.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// The text of the page of the screen, without the scratchpad.
    pub fn page(&self) -> String {
        self.lines
            .iter()
            .take(SCREEN_LINES - 1)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The title of the page of the screen.
    ///
    /// The original trims the first line of the screen before it compares it
    /// with the title that it expects.
    pub fn title(&self) -> String {
        self.lines
            .first()
            .map(|line| line.trim().to_owned())
            .unwrap_or_default()
    }

    /// The scratchpad of the CDU.
    pub fn scratchpad(&self) -> String {
        self.lines
            .get(SCREEN_LINES - 1)
            .map(|line| line.trim().to_owned())
            .unwrap_or_default()
    }

    /// The label of one of the keys of the CDU.
    ///
    /// The screen holds the label of a key in the line above the line of the
    /// key. The left column holds the first twelve glyphs of the line and the
    /// right column the last twelve.
    pub fn key_label(&self, number: usize, right: bool) -> String {
        let upper = self
            .lines
            .get(number * 2 - 1)
            .map(String::as_str)
            .unwrap_or("");
        let lower = self.lines.get(number * 2).map(String::as_str).unwrap_or("");
        let start = if right { 12 } else { 0 };
        format!("{} {}", slice(upper, start, 12), slice(lower, start, 12))
    }

    /// The value that one of the keys of the CDU shows.
    ///
    /// The original reads the value of a key out of the line of the key and
    /// strips the arrows and the percent sign that the CDU writes around it.
    pub fn key_value(&self, number: usize, right: bool) -> String {
        let lower = self.lines.get(number * 2).map(String::as_str).unwrap_or("");
        let start = if right { 12 } else { 0 };
        slice(lower, start, 12)
            .trim()
            .trim_matches(['<', '>'])
            .trim()
            .trim_end_matches('%')
            .trim()
            .to_owned()
    }
}

/// Takes a part of a line of the screen.
fn slice(line: &str, start: usize, length: usize) -> String {
    line.chars().skip(start).take(length).collect::<String>()
}

/// Decodes the screen of the CDU of the PMDG aircraft.
///
/// The original keeps the screen in a structure of a thousand and nine bytes:
/// the glyphs of the screen come first and the byte that tells whether the
/// CDU has power comes last.
pub fn decode_screen(bytes: &[u8]) -> Result<PmdgCduScreen, String> {
    if bytes.len() < CDU_SCREEN_SIZE as usize {
        return Err(format!(
            "The screen of the CDU of the PMDG aircraft holds {} bytes; the protocol expects {}.",
            bytes.len(),
            CDU_SCREEN_SIZE
        ));
    }
    let powered_byte = bytes[POWERED_OFFSET];
    if powered_byte > 1 {
        return Err(format!(
            "PMDG FO CDU Powered byte is invalid: {powered_byte}."
        ));
    }
    let powered = powered_byte != 0;
    let mut lines = Vec::with_capacity(SCREEN_LINES);
    for y in 0..SCREEN_LINES {
        let mut row = String::with_capacity(SCREEN_COLUMNS);
        for x in 0..SCREEN_COLUMNS {
            let symbol = bytes[(x * SCREEN_LINES + y) * 3];
            row.push(glyph(symbol));
        }
        lines.push(row);
    }
    Ok(PmdgCduScreen { powered, lines })
}

/// The glyph of one byte of the screen.
///
/// The original maps four bytes to the arrows of the CDU and keeps the
/// printable characters of ASCII. Every other byte is a space.
fn glyph(symbol: u8) -> char {
    match symbol {
        161 => '<',
        162 => '>',
        163 => '^',
        164 => 'v',
        32..=126 => symbol as char,
        _ => ' ',
    }
}

/// Decodes the unit of the weight of the PMDG 737.
///
/// The original reads the model of the aircraft and the unit of its weight
/// out of the same area of client data. A model of zero or a unit that is
/// neither zero nor one means that the aircraft did not report them.
pub fn decode_ng3_weight_unit(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 3 {
        return None;
    }
    let model = u16::from_le_bytes([bytes[0], bytes[1]]);
    let weight_in_kg = bytes[2];
    if model == 0 || weight_in_kg > 1 {
        return None;
    }
    Some(weight_in_kg != 0)
}

/// Decodes the unit of the weight of the PMDG 777.
///
/// The original reads the unit of the weight of the aircraft out of the area
/// of client data of the electronic flight bag of the PMDG 777.
pub fn decode_x777_weight_unit(bytes: &[u8]) -> Option<bool> {
    let weight_in_kg = *bytes.first()?;
    if weight_in_kg > 1 {
        return None;
    }
    Some(weight_in_kg != 0)
}

/// The session of the CDU of the PMDG 737.
///
/// The original reads the screen of the CDU before it presses a key, so that
/// it never sends a key to an aircraft that does not report its screen.
struct PmdgCduSession<'a> {
    ops: &'a Arc<dyn AircraftOps>,
    route: &'static str,
    title: String,
}

impl<'a> PmdgCduSession<'a> {
    /// Opens the session of the CDU of the PMDG 737.
    async fn open(ops: &'a Arc<dyn AircraftOps>) -> Result<Self, String> {
        let title = ops.aircraft_title();
        let session = Self {
            ops,
            route: PMDG_737_ROUTE,
            title,
        };
        session.check()?;
        let initial = match session.read().await {
            Ok(screen) => screen,
            Err(error) => {
                // The original turns a timeout of the first read into the
                // message about the broadcast of the screen.
                if error.contains("timed out") {
                    tracing::warn!(%error, "the screen of the CDU of the PMDG 737 did not answer");
                    return Err(CDU_READBACK_REQUIRED.to_owned());
                }
                return Err(error);
            }
        };
        if !initial.powered && initial.text().trim().is_empty() {
            tracing::warn!("the screen of the CDU of the PMDG 737 is blank");
            return Err(CDU_READBACK_REQUIRED.to_owned());
        }
        if !initial.powered {
            return Err(
                "PMDG FO CDU is not powered. CDU automation requires a powered screen.".to_owned(),
            );
        }
        Ok(session)
    }

    /// Checks that the aircraft still stands on the ground and that the
    /// session still belongs to the same aircraft.
    fn check(&self) -> Result<(), String> {
        if !self.ops.stationary() {
            return Err(
                "PMDG CDU automation suspended: aircraft is airborne or moving.".to_owned(),
            );
        }
        if !self.ops.connected() || self.ops.aircraft_title() != self.title {
            return Err("PMDG FO CDU aircraft or connection changed.".to_owned());
        }
        Ok(())
    }

    /// Reads the screen of the CDU.
    async fn read(&self) -> Result<PmdgCduScreen, String> {
        self.check()?;
        let screen = self.ops.read_pmdg_cdu_screen().await?;
        if !screen.powered {
            return Err("PMDG FO CDU lost power during the operation.".to_owned());
        }
        Ok(screen)
    }

    /// Whether the CDU shows the given page.
    async fn is_on_page(&self, expected_title: &str) -> Result<bool, String> {
        let screen = self.read().await?;
        Ok(screen.title().trim().eq_ignore_ascii_case(expected_title))
    }

    /// Waits for the screen of the CDU to match the predicate.
    async fn try_wait(
        &self,
        timeout_ms: u64,
        match_screen: impl Fn(&PmdgCduScreen) -> bool,
    ) -> Result<Option<PmdgCduScreen>, String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        loop {
            self.check()?;
            let screen = self.read().await?;
            if match_screen(&screen) {
                return Ok(Some(screen));
            }
            if std::time::Instant::now() >= deadline {
                return Ok(None);
            }
            tokio::time::sleep(std::time::Duration::from_millis(SCREEN_POLL_INTERVAL_MS)).await;
        }
    }

    /// Waits for the screen of the CDU to match the predicate.
    async fn wait(
        &self,
        match_screen: impl Fn(&PmdgCduScreen) -> bool,
        expected: &str,
    ) -> Result<PmdgCduScreen, String> {
        match self.try_wait(SCREEN_WAIT_TIMEOUT_MS, match_screen).await? {
            Some(screen) => Ok(screen),
            None => Err(format!(
                "PMDG FO CDU did not confirm {expected}. Operation stopped; see connector log for screen text."
            )),
        }
    }

    /// Sends one key of the CDU to the simulator.
    async fn press_key(&self, key: PmdgCduKey, delay_ms: u64) -> Result<(), String> {
        let event = key
            .simulator_event(self.route)
            .ok_or_else(|| format!("The CDU of the {} has no key {key:?}.", self.route))?;
        self.ops
            .press_pmdg_cdu_key(self.route, event, delay_ms)
            .await
    }

    /// Presses the key that opens the menu of the CDU.
    ///
    /// The original tries the second physical position of the key when the
    /// first one does not open the menu.
    async fn press_menu(&self, delay_ms: u64) -> Result<(), String> {
        let preferred = PmdgCduKey::Menu;
        let alternate = PmdgCduKey::MenuFans2B;
        self.press_key(preferred, delay_ms).await?;
        self.check()?;
        if self
            .try_wait(MENU_WAIT_TIMEOUT_MS, |screen| {
                screen.title().trim().eq_ignore_ascii_case("MENU")
            })
            .await?
            .is_none()
        {
            self.press_key(alternate, delay_ms).await?;
            self.check()?;
            if self
                .try_wait(MENU_WAIT_TIMEOUT_MS, |screen| {
                    screen.title().trim().eq_ignore_ascii_case("MENU")
                })
                .await?
                .is_none()
            {
                self.press_key(preferred, delay_ms).await?;
                self.check()?;
                if self
                    .try_wait(SCREEN_WAIT_TIMEOUT_MS, |screen| {
                        screen.title().trim().eq_ignore_ascii_case("MENU")
                    })
                    .await?
                    .is_none()
                {
                    return Err("PMDG FO CDU did not confirm MENU page title. Operation stopped; see connector log for screen text.".to_owned());
                }
            }
        }
        self.require_key_label(5, true, &["FS ACTIONS"]).await
    }

    /// Presses one key of the CDU.
    ///
    /// The original waits for the page of the CDU when it expects a page.
    async fn press(
        &self,
        key: PmdgCduKey,
        delay_ms: u64,
        expected: Option<&str>,
    ) -> Result<(), String> {
        self.check()?;
        if key == PmdgCduKey::Menu {
            return self.press_menu(delay_ms).await;
        }
        self.press_key(key, delay_ms).await?;
        self.check()?;
        if let Some(expected) = expected {
            self.wait(
                |screen| {
                    screen
                        .page()
                        .to_uppercase()
                        .contains(&expected.to_uppercase())
                },
                &format!("page containing {expected}"),
            )
            .await?;
        }
        Ok(())
    }

    /// Waits for the label of one of the keys of the CDU.
    async fn require_key_label(
        &self,
        number: usize,
        right: bool,
        labels: &[&str],
    ) -> Result<(), String> {
        let expected = format!(
            "LSK {number}{} label {}",
            if right { "R" } else { "L" },
            labels.join("/")
        );
        self.wait(
            |screen| {
                let label = screen.key_label(number, right).to_uppercase();
                labels
                    .iter()
                    .any(|text| label.contains(&text.to_uppercase()))
            },
            &expected,
        )
        .await?;
        Ok(())
    }

    /// Writes the amount of the fuel into the scratchpad of the CDU and
    /// hands it to the given key.
    async fn enter(&self, value: &str, insert_key: PmdgCduKey) -> Result<(), String> {
        let page_title = self.prepare_entry(value).await?;
        self.press(insert_key, 600, None).await?;
        let title = page_title.clone();
        self.wait(
            |screen| screen.title() == title && screen.scratchpad().is_empty(),
            "accepted entry (empty scratchpad)",
        )
        .await?;
        Ok(())
    }

    /// Writes the level of the load into the CDU of the aircraft.
    ///
    /// The original writes the level into the scratchpad of the CDU and waits
    /// until the key shows the level that it asked for. It tries twice.
    async fn enter_level(
        &self,
        percent: i64,
        page: &str,
        number: usize,
        right: bool,
    ) -> Result<(), String> {
        let value = percent.to_string();
        let title = self.read().await?.title();
        if !title.to_uppercase().contains(&page.to_uppercase()) {
            return Err(format!("PMDG reset is not on the {page} page."));
        }
        let key = key_for(number, right)
            .ok_or_else(|| format!("The CDU of the PMDG 737 has no key {number}."))?;
        for attempt in 1..=2 {
            self.check()?;
            self.require_key_label(number, right, &["LEVEL", "LOAD"])
                .await?;
            let screen = self.read().await?;
            if screen.title() != title {
                return Err("PMDG reset page changed before entry.".to_owned());
            }
            if screen.scratchpad() != value {
                self.prepare_entry(&value).await?;
            }
            self.press_key(key, 600).await?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let screen = self.read().await?;
                if screen.title() != title {
                    return Err("PMDG reset page changed after entry.".to_owned());
                }
                if screen.scratchpad().is_empty() && screen.key_value(number, right) == value {
                    return Ok(());
                }
                if std::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            tracing::warn!(attempt, "the CDU of the PMDG 737 did not confirm the level");
        }
        Err(format!(
            "PMDG {page} reset was not confirmed after two LSK {number}{} attempts. Reset stopped.",
            if right { "R" } else { "L" }
        ))
    }

    /// Clears the scratchpad of the CDU and writes the value into it.
    async fn prepare_entry(&self, value: &str) -> Result<String, String> {
        let mut screen = self.read().await?;
        let page_title = screen.title();
        for _ in 0..30 {
            if screen.scratchpad().is_empty() {
                break;
            }
            self.press(PmdgCduKey::Clear, 55, None).await?;
            screen = self.read().await?;
            if screen.title() != page_title {
                return Err("PMDG FO CDU page changed while clearing the scratchpad.".to_owned());
            }
        }
        if !screen.scratchpad().is_empty() {
            return Err("PMDG FO CDU scratchpad could not be cleared.".to_owned());
        }
        for character in value.chars() {
            let key = match character {
                '.' => PmdgCduKey::Dot,
                '0'..='9' => PmdgCduKey::Digit(character as u8 - b'0'),
                _ => {
                    return Err(format!("Unsupported CDU digit: {character}"));
                }
            };
            self.press(key, 75, None).await?;
        }
        let title = page_title.clone();
        let expected = format!("scratchpad '{value}' on the selected page");
        self.wait(
            |screen| screen.title() == title && screen.scratchpad() == value,
            &expected,
        )
        .await?;
        Ok(page_title)
    }
}

/// The amount of the fuel that the CDU of the aircraft receives.
///
/// The original rounds the amount away from zero and writes the amount in the
/// unit of the aircraft.
pub fn cdu_fuel_value(fuel_kg: f64, unit_is_kg: bool) -> Result<i64, String> {
    if !fuel_kg.is_finite() {
        return Err("The amount of the fuel must be a number.".to_owned());
    }
    let safe_fuel_kg = fuel_kg.max(0.0);
    let amount = if unit_is_kg {
        safe_fuel_kg
    } else {
        safe_fuel_kg * POUNDS_PER_KILOGRAM
    };
    let rounded = crate::fuel_core::round_away_from_zero(amount);
    if rounded > i32::MAX as f64 {
        return Err("The amount of the fuel is too large.".to_owned());
    }
    Ok(rounded as i64)
}

/// Writes the fuel of the PMDG aircraft through its CDU.
///
/// The original drives the right CDU of the PMDG 737 and the centre CDU of
/// the PMDG 777. The PMDG 777 does not read its screen, so the port drives it
/// the same way.
pub async fn set_fuel_via_cdu(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    fuel_kg: f64,
    manual_unit_is_kg: Option<bool>,
) -> Result<(), String> {
    let unit_is_kg = cdu_fuel_unit(ops, route, manual_unit_is_kg).await?;
    let value = cdu_fuel_value(fuel_kg, unit_is_kg)?;
    if route == PMDG_777_ROUTE {
        return set_777_fuel_via_cdu(ops, value).await;
    }
    set_737_fuel_via_cdu(ops, value).await
}

/// The unit of the weight of the PMDG aircraft.
///
/// The original reads the unit from the data of the electronic flight bag of
/// the aircraft. The PMDG 737 refuses the order when the unit does not
/// arrive, while the PMDG 777 falls back to kilograms.
pub async fn cdu_fuel_unit(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    manual_unit_is_kg: Option<bool>,
) -> Result<bool, String> {
    weight_unit(ops, route, manual_unit_is_kg, PMDG_737_UNITS_UNKNOWN).await
}

/// The unit of the weight of the PMDG aircraft.
///
/// The original reads the unit from the data of the electronic flight bag of
/// the aircraft. The PMDG 737 refuses the order when the unit does not
/// arrive, while the PMDG 777 falls back to kilograms. The message names the
/// operation that the order asks for.
async fn weight_unit(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    manual_unit_is_kg: Option<bool>,
    unknown: &str,
) -> Result<bool, String> {
    if let Some(manual) = manual_unit_is_kg {
        return Ok(manual);
    }
    let detected = ops.read_pmdg_weight_unit(route).await?;
    match (route, detected) {
        (PMDG_777_ROUTE, detected) => Ok(detected.unwrap_or(true)),
        (_, Some(detected)) => Ok(detected),
        (_, None) => Err(unknown.to_owned()),
    }
}

/// The value that the CDU of the aircraft receives for the zero fuel weight.
///
/// The original rounds the amount away from zero, writes it in thousands of
/// the unit of the aircraft and computes the amount that it commanded.
pub fn cdu_zfw_value(zfw_kg: f64, unit_is_kg: bool) -> Result<(String, f64), String> {
    if !zfw_kg.is_finite() || zfw_kg <= 0.0 {
        return Err("The zero fuel weight must be a positive number.".to_owned());
    }
    let amount = if unit_is_kg {
        zfw_kg
    } else {
        zfw_kg * POUNDS_PER_KILOGRAM
    };
    let thousands = round_away_from_zero(amount / 1000.0, 1);
    let entry = format!("{thousands:.1}");
    let divisor = if unit_is_kg { 1.0 } else { POUNDS_PER_KILOGRAM };
    let commanded_kg = thousands * 1000.0 / divisor;
    Ok((entry, commanded_kg))
}

/// Writes the zero fuel weight of the PMDG 737 through its right CDU.
///
/// The original drives the right CDU of the aircraft to the page of the
/// payload and writes the zero fuel weight into it. It returns the amount
/// that it commanded, which the CDU rounds to thousands of its unit.
pub async fn set_zfw_via_cdu(
    ops: &Arc<dyn AircraftOps>,
    zfw_kg: f64,
    manual_unit_is_kg: Option<bool>,
) -> Result<f64, String> {
    let unit_is_kg = weight_unit(
        ops,
        PMDG_737_ROUTE,
        manual_unit_is_kg,
        PMDG_737_ZFW_UNITS_UNKNOWN,
    )
    .await?;
    let (entry, commanded_kg) = cdu_zfw_value(zfw_kg, unit_is_kg)?;
    set_737_zfw_via_cdu(ops, &entry).await?;
    Ok(commanded_kg)
}

/// Writes the level of the load of the PMDG 737 into its right CDU.
///
/// The original sets the level of the load to zero through the third key of
/// the right column of the page of the payload, so that the boarding starts
/// from an empty aircraft.
pub async fn reset_payload_load_level_via_cdu(ops: &Arc<dyn AircraftOps>) -> Result<(), String> {
    let session = PmdgCduSession::open(ops).await?;
    navigate_to_payload(&session, false).await?;
    session.require_key_label(3, true, &["LOAD"]).await?;
    session.enter_level(0, "PAYLOAD", 3, true).await
}

/// Writes the zero fuel weight of the PMDG 737 through the right CDU.
///
/// The original reads the screen of the CDU before every step and starts the
/// walkthrough once more when the aircraft does not confirm a step.
async fn set_737_zfw_via_cdu(ops: &Arc<dyn AircraftOps>, entry: &str) -> Result<(), String> {
    let session = PmdgCduSession::open(ops).await?;

    let mut last_error = None;
    for attempt in 1..=2 {
        session.check()?;
        let recovering = attempt == 2;
        let result = if recovering {
            // The original restarts the walkthrough from the menu of the
            // aircraft when the first attempt failed.
            session.read().await?;
            session.press(PmdgCduKey::Menu, 450, None).await?;
            walkthrough_737_zfw(&session, entry, true).await
        } else {
            walkthrough_737_zfw(&session, entry, false).await
        };
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                if attempt == 1 && is_recoverable(&error) {
                    tracing::warn!(%error, "the walkthrough of the CDU of the PMDG 737 failed");
                    last_error = Some(error);
                    continue;
                }
                return Err(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        "PMDG FO CDU did not confirm the entry of the zero fuel weight.".to_owned()
    }))
}

/// Walks the PMDG 737 to the page of the payload and writes the zero fuel
/// weight.
///
/// The original skips the walkthrough when the CDU already shows the page of
/// the payload.
async fn walkthrough_737_zfw(
    session: &PmdgCduSession<'_>,
    entry: &str,
    recovering: bool,
) -> Result<(), String> {
    navigate_to_payload(session, recovering).await?;
    session.require_key_label(2, true, &["ZFW"]).await?;
    session.enter(entry, PmdgCduKey::R2).await
}

/// Walks the PMDG 737 to the page of the payload.
///
/// The original opens the menu of the aircraft, chooses the page of the
/// actions of the simulator and then the page of the payload.
async fn navigate_to_payload(session: &PmdgCduSession<'_>, recovering: bool) -> Result<(), String> {
    if !recovering && session.is_on_page("PAYLOAD").await? {
        tracing::info!("the CDU of the PMDG 737 already shows the page of the payload");
        return Ok(());
    }
    if !recovering {
        session
            .press(PmdgCduKey::Menu, 450, Some("FS ACTIONS"))
            .await?;
    }
    session.require_key_label(5, true, &["FS ACTIONS"]).await?;
    session
        .press(PmdgCduKey::R5, 450, Some("FS ACTIONS"))
        .await?;
    session.require_key_label(2, false, &["PAYLOAD"]).await?;
    session.press(PmdgCduKey::L2, 450, Some("PAYLOAD")).await?;
    Ok(())
}

/// Rounds a value away from zero, the way the original rounds the amount of
/// the CDU.
fn round_away_from_zero(value: f64, digits: u32) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let factor = 10f64.powi(digits as i32);
    let scaled = value * factor;
    if !scaled.is_finite() {
        return value;
    }
    if scaled >= 0.0 {
        (scaled + 0.5).floor() / factor
    } else {
        (scaled - 0.5).ceil() / factor
    }
}

/// The key of the CDU that belongs to a position of a column.
///
/// The original keeps the six keys of both columns in one enumeration.
fn key_for(number: usize, right: bool) -> Option<PmdgCduKey> {
    match (number, right) {
        (1, false) => Some(PmdgCduKey::L1),
        (2, false) => Some(PmdgCduKey::L2),
        (3, false) => Some(PmdgCduKey::L3),
        (4, false) => Some(PmdgCduKey::L4),
        (5, false) => Some(PmdgCduKey::L5),
        (6, false) => Some(PmdgCduKey::L6),
        (1, true) => Some(PmdgCduKey::R1),
        (2, true) => Some(PmdgCduKey::R2),
        (3, true) => Some(PmdgCduKey::R3),
        (4, true) => Some(PmdgCduKey::R4),
        (5, true) => Some(PmdgCduKey::R5),
        (6, true) => Some(PmdgCduKey::R6),
        _ => None,
    }
}

/// Writes the fuel of the PMDG 737 through the right CDU of the aircraft.
///
/// The original reads the screen of the CDU before every step and starts the
/// walkthrough once more when the aircraft does not confirm a step.
async fn set_737_fuel_via_cdu(ops: &Arc<dyn AircraftOps>, value: i64) -> Result<(), String> {
    let session = PmdgCduSession::open(ops).await?;

    let mut last_error = None;
    for attempt in 1..=2 {
        session.check()?;
        let recovering = attempt == 2;
        let result = if recovering {
            // The original restarts the walkthrough from the menu of the
            // aircraft when the first attempt failed.
            session.read().await?;
            session.press(PmdgCduKey::Menu, 450, None).await?;
            walkthrough_737(&session, value, true).await
        } else {
            walkthrough_737(&session, value, false).await
        };
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                if attempt == 1 && is_recoverable(&error) {
                    tracing::warn!(%error, "the walkthrough of the CDU of the PMDG 737 failed");
                    last_error = Some(error);
                    continue;
                }
                return Err(error);
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| "PMDG FO CDU did not confirm the entry of the fuel.".to_owned()))
}

/// Walks the PMDG 737 to the page of the fuel and writes the amount.
///
/// The original skips the walkthrough when the CDU already shows the page of
/// the fuel.
async fn walkthrough_737(
    session: &PmdgCduSession<'_>,
    value: i64,
    recovering: bool,
) -> Result<(), String> {
    if !recovering && session.is_on_page("FUEL").await? {
        tracing::info!("the CDU of the PMDG 737 already shows the page of the fuel");
    } else {
        if !recovering {
            session
                .press(PmdgCduKey::Menu, 450, Some("FS ACTIONS"))
                .await?;
        }
        session.require_key_label(5, true, &["FS ACTIONS"]).await?;
        session
            .press(PmdgCduKey::R5, 450, Some("FS ACTIONS"))
            .await?;
        session.require_key_label(1, false, &["FUEL"]).await?;
        session.press(PmdgCduKey::L1, 450, Some("FUEL")).await?;
    }
    session.require_key_label(1, false, &["TOTAL"]).await?;
    session.enter(&value.to_string(), PmdgCduKey::L1).await
}

/// Writes the fuel of the PMDG 777 through the centre CDU of the aircraft.
///
/// The original does not read the screen of the CDU of the PMDG 777. It
/// clears the scratchpad, types the amount and confirms it.
async fn set_777_fuel_via_cdu(ops: &Arc<dyn AircraftOps>, value: i64) -> Result<(), String> {
    let press = |key: PmdgCduKey, delay_ms: u64| async move {
        let event = key
            .simulator_event(PMDG_777_ROUTE)
            .ok_or_else(|| format!("The centre CDU of the PMDG 777 has no key {key:?}."))?;
        ops.press_pmdg_cdu_key(PMDG_777_ROUTE, event, delay_ms)
            .await
    };

    press(PmdgCduKey::Menu, 450).await?;
    press(PmdgCduKey::R6, 450).await?;
    press(PmdgCduKey::L1, 450).await?;
    for _ in 0..10 {
        press(PmdgCduKey::Clear, 55).await?;
    }
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    for character in value.to_string().chars() {
        let digit = character
            .to_digit(10)
            .ok_or_else(|| format!("Unsupported CDU digit: {character}"))?;
        press(PmdgCduKey::Digit(digit as u8), 75).await?;
    }
    press(PmdgCduKey::L1, 600).await
}

/// Whether the failure of the walkthrough may be retried.
///
/// The original starts the walkthrough once more when the aircraft refused a
/// step or did not answer in time. It does not retry when the aircraft moved
/// or when the connection changed.
fn is_recoverable(error: &str) -> bool {
    !error.contains("readback is required")
        && !error.contains("airborne or moving")
        && !error.contains("aircraft or connection changed")
}

#[cfg(test)]
mod tests {
    use super::{
        cdu_fuel_value, cdu_zfw_value, decode_ng3_weight_unit, decode_screen,
        decode_x777_weight_unit, PmdgCduKey, PmdgCduScreen, CDU_SCREEN_SIZE, PMDG_737_ROUTE,
        PMDG_777_ROUTE,
    };

    /// Builds the bytes of a screen of the CDU.
    fn screen_bytes(lines: &[&str], powered: bool) -> Vec<u8> {
        let mut bytes = vec![32_u8; CDU_SCREEN_SIZE as usize];
        for (y, line) in lines.iter().enumerate() {
            for (x, character) in line.chars().enumerate() {
                bytes[(x * 14 + y) * 3] = character as u8;
            }
        }
        bytes[1008] = u8::from(powered);
        bytes
    }

    #[test]
    fn decodes_the_screen_of_the_cdu() {
        let bytes = screen_bytes(&["MENU", "     FS ACTIONS"], true);
        let screen = decode_screen(&bytes).expect("the screen of the CDU");
        assert!(screen.powered);
        assert_eq!(screen.title(), "MENU");
        assert_eq!(screen.lines[1], "     FS ACTIONS         ");
        assert_eq!(screen.scratchpad(), "");
    }

    #[test]
    fn reads_the_label_of_a_key() {
        // The original reads the label of the left column of a key out of
        // the first twelve glyphs of the line and the label of the right
        // column out of the last twelve glyphs of the line.
        let screen = PmdgCduScreen {
            powered: true,
            lines: vec![
                "MENU                 ".to_owned(),
                "FUEL         FS ACTI".to_owned(),
                "                    ".to_owned(),
                "TOTAL                ".to_owned(),
                "                    ".to_owned(),
            ],
        };
        assert!(screen.key_label(1, false).contains("FUEL"));
        assert!(screen.key_label(1, true).contains("FS ACTI"));
        assert!(screen.key_label(2, false).contains("TOTAL"));
    }

    #[test]
    fn refuses_a_screen_with_a_broken_power_byte() {
        let mut bytes = screen_bytes(&["MENU"], true);
        bytes[1008] = 7;
        let error = decode_screen(&bytes).expect_err("the broken screen");
        assert!(error.contains("Powered byte is invalid: 7"));
    }

    #[test]
    fn refuses_a_short_screen() {
        let error = decode_screen(&[0_u8; 10]).expect_err("the short screen");
        assert!(error.contains("the protocol expects 1009"));
    }

    #[test]
    fn maps_the_arrows_of_the_cdu() {
        let mut bytes = screen_bytes(&["<^>v"; 14], true);
        bytes[0] = 161;
        bytes[3] = 162;
        bytes[6] = 163;
        bytes[9] = 164;
        let screen = decode_screen(&bytes).expect("the screen of the CDU");
        assert!(screen.lines[0].starts_with("<^>v"));
        assert_eq!(screen.lines[0].chars().count(), 24);
    }

    #[test]
    fn names_the_events_of_the_cdu() {
        assert_eq!(
            PmdgCduKey::Menu.simulator_event(PMDG_737_ROUTE),
            Some(70_255)
        );
        assert_eq!(
            PmdgCduKey::MenuFans2B.simulator_event(PMDG_737_ROUTE),
            Some(70_261)
        );
        assert_eq!(PmdgCduKey::L1.simulator_event(PMDG_737_ROUTE), Some(70_238));
        assert_eq!(PmdgCduKey::R5.simulator_event(PMDG_737_ROUTE), Some(70_248));
        assert_eq!(
            PmdgCduKey::Digit(0).simulator_event(PMDG_737_ROUTE),
            Some(70_275)
        );
        assert_eq!(
            PmdgCduKey::Digit(9).simulator_event(PMDG_737_ROUTE),
            Some(70_273)
        );
        assert_eq!(
            PmdgCduKey::Dot.simulator_event(PMDG_737_ROUTE),
            Some(70_274)
        );
        assert_eq!(
            PmdgCduKey::Clear.simulator_event(PMDG_737_ROUTE),
            Some(70_306)
        );
        assert_eq!(
            PmdgCduKey::Menu.simulator_event(PMDG_777_ROUTE),
            Some(70_307)
        );
        assert_eq!(PmdgCduKey::R6.simulator_event(PMDG_777_ROUTE), Some(70_296));
        assert_eq!(
            PmdgCduKey::Digit(0).simulator_event(PMDG_777_ROUTE),
            Some(70_321)
        );
        assert_eq!(
            PmdgCduKey::Digit(9).simulator_event(PMDG_777_ROUTE),
            Some(70_319)
        );
        // The keys of the CDU of the PMDG 777 are the only ones of the centre
        // CDU, so the other keys have no event.
        assert_eq!(PmdgCduKey::R5.simulator_event(PMDG_777_ROUTE), None);
    }

    #[test]
    fn rounds_the_amount_of_the_fuel_away_from_zero() {
        assert_eq!(cdu_fuel_value(1_234.5, true).unwrap(), 1_235);
        assert_eq!(cdu_fuel_value(-10.0, true).unwrap(), 0);
        assert_eq!(cdu_fuel_value(1.0, false).unwrap(), 2);
    }

    #[test]
    fn writes_the_zero_fuel_weight_in_thousands_of_the_unit() {
        // The original writes the amount in thousands of the unit of the
        // aircraft, with one decimal, and computes the amount that it
        // commanded.
        let (entry, commanded) = cdu_zfw_value(50_000.0, true).unwrap();
        assert_eq!(entry, "50.0");
        assert_eq!(commanded, 50_000.0);

        let (entry, commanded) = cdu_zfw_value(50_000.0, false).unwrap();
        assert_eq!(entry, "110.2");
        // The CDU rounds the amount down to the nearest ten kilograms, so the
        // amount that it commands lies a little below the target.
        assert!(commanded < 50_000.0 && commanded > 49_980.0);

        assert!(cdu_zfw_value(0.0, true).is_err());
    }

    #[test]
    fn decodes_the_unit_of_the_weight_of_the_pmdg_737() {
        assert_eq!(decode_ng3_weight_unit(&[1, 0, 1]), Some(true));
        assert_eq!(decode_ng3_weight_unit(&[1, 0, 0]), Some(false));
        // A model of zero means that the aircraft did not report its data.
        assert_eq!(decode_ng3_weight_unit(&[0, 0, 1]), None);
        assert_eq!(decode_ng3_weight_unit(&[1, 0, 2]), None);
    }

    #[test]
    fn decodes_the_unit_of_the_weight_of_the_pmdg_777() {
        assert_eq!(decode_x777_weight_unit(&[1]), Some(true));
        assert_eq!(decode_x777_weight_unit(&[0]), Some(false));
        assert_eq!(decode_x777_weight_unit(&[2]), None);
    }
}
