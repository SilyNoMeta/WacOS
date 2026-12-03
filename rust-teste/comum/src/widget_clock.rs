pub const KEY: &str = "relogioCidades";
pub const DEFAULT: &str = "Cupertino|Pacific Standard Time;Tóquio|Tokyo Standard Time;Sydney|AUS Eastern Standard Time;Paris|Romance Standard Time";
pub const MAX_CITIES: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct City {
    pub name: String,
    pub tz: String,
}

pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains([';', '|', '\r', '\n', '\0'])
}

pub fn parse(value: &str) -> Vec<City> {
    value.split(';').filter_map(|entry| {
        let (name, tz) = entry.split_once('|')?;
        (valid_name(name) && valid_name(tz)).then(|| City { name: name.into(), tz: tz.into() })
    }).take(MAX_CITIES).collect()
}

pub fn serialize(cities: &[City]) -> String {
    cities.iter().map(|city| format!("{}|{}", city.name, city.tz)).collect::<Vec<_>>().join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_legacy_order_and_unicode_when_saving() {
        let cities = parse(DEFAULT);
        assert_eq!(cities.len(), MAX_CITIES);
        assert_eq!(cities[1].name, "Tóquio");
        assert_eq!(serialize(&cities), DEFAULT);
    }

    #[test]
    fn rejects_broken_entries_and_keeps_an_empty_list() {
        assert!(parse("").is_empty());
        assert!(parse("invalid;|UTC;Paris|;name|bad|zone").is_empty());
        assert_eq!(parse(&(DEFAULT.to_owned() + ";Londres|GMT Standard Time")), parse(DEFAULT));
    }
}
