//! The adapter of the FS Labs aircraft.
//!
//! The original connector writes the total fuel of the FS Labs aircraft
//! through the HTTP service that the aircraft runs on the loopback
//! interface:
//!
//! ```text
//! GET http://localhost:8080/Sim/SetFuel?Fuel=<the total fuel in kilograms>
//! ```
//!
//! The port keeps the same contract. The address of the service is
//! configurable, so that the tests can point the route at a mock service.

use std::sync::Arc;

use tokio::sync::OnceCell;

/// The address of the service that writes the fuel of the FS Labs aircraft.
pub const FSLABS_SET_FUEL_URL: &str = "http://localhost:8080/Sim/SetFuel";

/// The client of the service of the FS Labs aircraft.
#[derive(Clone, Default)]
pub struct FslabsClient {
    http: Arc<OnceCell<reqwest::Client>>,
    url: Arc<std::sync::RwLock<String>>,
}

impl FslabsClient {
    /// Builds a client.
    pub fn new() -> Self {
        Self::default()
    }

    /// Selects the address of the service.
    ///
    /// The address of the service is configurable so that the tests can
    /// point the route at a mock service.
    pub fn set_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.url.write() {
            *configured = url.unwrap_or_else(|| FSLABS_SET_FUEL_URL.to_owned());
        }
    }

    /// The address of the service.
    fn url(&self) -> String {
        self.url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| FSLABS_SET_FUEL_URL.to_owned())
    }

    /// The HTTP client of the service.
    async fn client(&self) -> Result<&reqwest::Client, String> {
        self.http
            .get_or_try_init(|| async {
                reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(15))
                    .build()
                    .map_err(|error| error.to_string())
            })
            .await
    }

    /// Writes the total fuel of the aircraft.
    ///
    /// The original formats the amount with three decimals and without the
    /// zeros that carry no meaning, and it refuses an answer that does not
    /// carry a successful status.
    pub async fn set_fuel(&self, total_kg: f64) -> Result<(), String> {
        let amount = format_fuel_value(total_kg);
        let url = format!("{}?Fuel={}", self.url(), encode_query_value(&amount));
        let client = self.client().await?;
        let response = client
            .get(url)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let detail = if body.trim().is_empty() {
                status
                    .canonical_reason()
                    .unwrap_or("the request failed")
                    .to_owned()
            } else {
                body.trim().to_owned()
            };
            return Err(format!(
                "FSLabs SetFuel endpoint returned {}: {detail}",
                status.as_u16()
            ));
        }
        Ok(())
    }
}

/// The amount of fuel that the original sends to the service.
///
/// The original writes the amount with the format `0.###`, so it keeps at
/// most three decimals and drops the zeros that carry no meaning. The format
/// of .NET rounds a half away from zero.
pub(crate) fn format_fuel_value(total_kg: f64) -> String {
    let amount = if total_kg.is_finite() && total_kg > 0.0 {
        total_kg
    } else {
        0.0
    };
    let scaled = amount * 1000.0;
    let rounded = if scaled >= 0.0 {
        (scaled + 0.5).floor()
    } else {
        (scaled - 0.5).ceil()
    };
    let mut text = format!("{:.3}", rounded / 1000.0);
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

/// Escapes the value of a query parameter.
///
/// The original escapes the amount with `Uri.EscapeDataString`.
fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => {
                encoded.push('%');
                encoded.push_str(&format!("{byte:02X}"));
            }
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::{encode_query_value, format_fuel_value};

    #[test]
    fn formats_the_amount_of_the_fuel_like_the_original() {
        assert_eq!(format_fuel_value(1000.0), "1000");
        assert_eq!(format_fuel_value(1000.5), "1000.5");
        assert_eq!(format_fuel_value(1000.1234), "1000.123");
        assert_eq!(format_fuel_value(1000.0005), "1000.001");
        assert_eq!(format_fuel_value(-5.0), "0");
    }

    #[test]
    fn escapes_the_value_of_the_query() {
        assert_eq!(encode_query_value("1000.5"), "1000.5");
        assert_eq!(encode_query_value("a b"), "a%20b");
    }
}
