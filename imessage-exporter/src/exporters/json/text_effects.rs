use std::borrow::Cow;

use jzon::{JsonValue, object};

use imessage_database::message_types::text_effects::{
    animation::Animation,
    detected::{
        address::DetectedAddress, currency::DetectedCurrency, flight::Flight,
        shipment_tracking::ShipmentTracking, unit::Unit,
    },
    style::Style,
    text_effect::TextEffect,
};

use crate::exporters::{formatter::TextEffectFormatter, json::JSON};

/// Each hook returns one serialized JSON object that describes the effect.
/// The text itself is carried by the enclosing segment, so it is not repeated.
impl<'a> TextEffectFormatter<'a> for JSON<'a> {
    fn format_effect(&'a self, text: &'a str, effect: &'a TextEffect) -> Cow<'a, str> {
        match effect {
            // Plain text has no effect to describe.
            TextEffect::Default => Cow::Borrowed("null"),
            TextEffect::Mention(mentioned) => Cow::Owned(self.format_mention(text, mentioned)),
            TextEffect::Link(url) => Cow::Owned(self.format_link(text, url)),
            TextEffect::OTP => Cow::Owned(self.format_otp(text)),
            TextEffect::Address(address) => Cow::Owned(self.format_address(text, address)),
            TextEffect::Styles(styles) => Cow::Owned(self.format_styles(text, styles)),
            TextEffect::Animated(animation) => Cow::Owned(self.format_animated(text, animation)),
            TextEffect::Conversion(unit) => Cow::Owned(self.format_conversion(text, unit)),
            TextEffect::Currency(currency) => Cow::Owned(self.format_currency(text, currency)),
            TextEffect::Tracking(tracking) => Cow::Owned(self.format_tracking(text, tracking)),
            TextEffect::Flight(flight) => Cow::Owned(self.format_flight(text, flight)),
        }
    }

    fn format_mention(&self, _: &str, mentioned: &str) -> String {
        object! { "type": "mention", handle: mentioned }.dump()
    }

    fn format_link(&self, _: &str, url: &str) -> String {
        object! { "type": "link", url: url }.dump()
    }

    fn format_otp(&self, _: &str) -> String {
        object! { "type": "one_time_code" }.dump()
    }

    fn format_address(&self, _: &str, address: &DetectedAddress) -> String {
        object! {
            "type": "address",
            full: address.full.as_str(),
            street: address.street.as_deref(),
            street_number: address.street_number.as_deref(),
            street_name: address.street_name.as_deref(),
            city: address.city.as_deref(),
            state: address.state.as_deref(),
            zip: address.zip.as_deref(),
            country: address.country.as_deref(),
            country_code: address.country_code.as_deref(),
        }
        .dump()
    }

    fn format_conversion(&self, _: &str, unit: &Unit) -> String {
        let unit = match unit {
            Unit::Unknown(name) => name.clone(),
            other => format!("{other:?}"),
        };
        object! { "type": "conversion", unit: unit }.dump()
    }

    fn format_currency(&self, _: &str, currency: &DetectedCurrency) -> String {
        object! {
            "type": "currency",
            symbol: currency.symbol.as_str(),
            amount: currency.amount.as_str(),
        }
        .dump()
    }

    fn format_tracking(&self, _: &str, tracking: &ShipmentTracking) -> String {
        object! {
            "type": "tracking",
            carrier: tracking.carrier.as_deref(),
            number: tracking.number.as_str(),
        }
        .dump()
    }

    fn format_flight(&self, _: &str, flight: &Flight) -> String {
        object! {
            "type": "flight",
            airline: flight.airline.as_deref(),
            number: flight.number.as_str(),
        }
        .dump()
    }

    fn format_styles(&self, _: &str, styles: &[Style]) -> String {
        let styles: Vec<JsonValue> = styles
            .iter()
            .map(|style| {
                match style {
                    Style::Bold => "bold",
                    Style::Italic => "italic",
                    Style::Strikethrough => "strikethrough",
                    Style::Underline => "underline",
                }
                .into()
            })
            .collect();
        object! { "type": "styles", styles: styles }.dump()
    }

    fn format_animated(&self, _: &str, animation: &Animation) -> String {
        let animation: JsonValue = match animation {
            Animation::Unknown(code) => (*code).into(),
            other => format!("{other:?}").to_lowercase().into(),
        };
        object! { "type": "animation", animation: animation }.dump()
    }
}
