//! php-cgi workers per PHP version (a port of services/php-cgi.ts's worker rules, #187). Only
//! Windows runs php-cgi pools (PHP_FCGI_CHILDREN); php-fpm elsewhere ignores the count.

use std::collections::BTreeMap;

use serde_json::Value;

pub const DEFAULT: u16 = 4;
pub const MIN: u16 = 1;
pub const MAX: u16 = 32;

fn valid(v: &Value) -> Option<u16> {
    let n = v.as_f64()?;
    (n.fract() == 0.0 && n >= f64::from(MIN) && n <= f64::from(MAX)).then_some(n as u16)
}

/// phpCgiWorkersFor: the saved count for `version`; unset, out of range or not a whole number
/// (a hand-edited config.toml) is the default, so a bad value never keeps PHP from starting.
pub fn workers_for(map: &BTreeMap<String, Value>, version: &str) -> u16 {
    map.get(version).and_then(valid).unwrap_or(DEFAULT)
}

/// assertPhpCgiWorkers: a count the user asked for.
pub fn check(v: &Value) -> Result<u16, String> {
    valid(v).ok_or_else(|| format!("PHP workers must be a whole number from {MIN} to {MAX}."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_values_in_range_count_and_others_are_the_default() {
        let m: BTreeMap<String, Value> = [("8.4.27".to_string(), json!(8)), ("8.3.1".into(), json!(99)), ("8.2.1".into(), json!(2.5)), ("8.1.1".into(), json!("6"))].into();
        assert_eq!((workers_for(&m, "8.4.27"), workers_for(&m, "8.3.1"), workers_for(&m, "8.2.1"), workers_for(&m, "8.1.1"), workers_for(&m, "7.4")), (8, 4, 4, 4, 4));
        assert_eq!(check(&json!(32)), Ok(32));
        for bad in [json!(0), json!(33), json!(1.5), json!("4"), json!(null)] {
            assert_eq!(check(&bad).unwrap_err(), "PHP workers must be a whole number from 1 to 32.");
        }
    }
}
