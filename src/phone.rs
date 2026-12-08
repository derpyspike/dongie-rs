// SPDX-License-Identifier: EUPL-1.2
//! Phone number matching with country codes. The same rules exist in
//! web/index.html (sameNumber) and dongie-ims (known.go); keep them in step.
//!
//! - "+…" and "00…" are international.
//! - A national number gets the SIM's country code (one leading 0 dropped,
//!   except Italy, where it is part of the number; NANP's leading 1 handled).
//! - A contact with a country code also matches a caller ID without one,
//!   whatever the SIM (its national digits must end the contact's number).
//! - A contact without a country code matches callers of the SIM's country only.
//! - Short codes (5 digits or fewer) only match exactly.
//! - Without a known SIM country: the old rule (same last 9+ digits).

/// E.164 country calling code for a SIM's MCC (first 3 digits of MCC+MNC).
pub fn cc_for_mcc(mcc: &str) -> Option<&'static str> {
    Some(match mcc {
        "202" => "30",
        "204" => "31",
        "206" => "32",
        "208" => "33",
        "212" => "377",
        "213" => "376",
        "214" => "34",
        "216" => "36",
        "218" => "387",
        "219" => "385",
        "220" => "381",
        "222" => "39",
        "226" => "40",
        "228" => "41",
        "230" => "420",
        "231" => "421",
        "232" => "43",
        "234" | "235" => "44",
        "238" => "45",
        "240" => "46",
        "242" => "47",
        "244" => "358",
        "246" => "370",
        "247" => "371",
        "248" => "372",
        "250" => "7",
        "255" => "380",
        "257" => "375",
        "259" => "373",
        "260" => "48",
        "262" => "49",
        "266" => "350",
        "268" => "351",
        "270" => "352",
        "272" => "353",
        "274" => "354",
        "276" => "355",
        "278" => "356",
        "280" => "357",
        "282" => "995",
        "283" => "374",
        "284" => "359",
        "286" => "90",
        "288" => "298",
        "293" => "386",
        "294" => "389",
        "295" => "423",
        "297" => "382",
        "302" | "310" | "311" | "312" | "313" | "314" | "315" | "316" => "1",
        "334" => "52",
        "404" | "405" => "91",
        "420" => "966",
        "424" => "971",
        "425" => "972",
        "440" | "441" => "81",
        "450" => "82",
        "460" => "86",
        "505" => "61",
        "530" => "64",
        "602" => "20",
        "604" => "212",
        "655" => "27",
        "716" => "51",
        "722" => "54",
        "724" => "55",
        "730" => "56",
        "732" => "57",
        "748" => "598",
        _ => return None,
    })
}

/// Country code for a SIM's MCC+MNC ("21407" -> "34").
pub fn cc_for_sim(mccmnc: &str) -> Option<&'static str> {
    mccmnc.get(..3).and_then(cc_for_mcc)
}

fn digits(n: &str) -> String {
    n.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// International form without the '+' (digits only), when it can be known.
fn international(n: &str, cc: &str) -> Option<String> {
    let d = digits(n);
    if n.trim_start().starts_with('+') {
        return (!d.is_empty()).then_some(d);
    }
    if let Some(rest) = d.strip_prefix("00") {
        return (!rest.is_empty()).then(|| rest.to_string());
    }
    if cc.is_empty() || d.len() <= 5 {
        return None;
    }
    Some(match cc {
        "39" => format!("39{d}"),
        "1" if d.len() == 11 && d.starts_with('1') => d,
        _ => format!("{cc}{}", d.strip_prefix('0').unwrap_or(&d)),
    })
}

fn is_international(n: &str) -> bool {
    n.trim_start().starts_with('+') || digits(n).starts_with("00")
}

/// Does `caller` (a caller ID or SMS sender) belong to the contact number
/// `contact`? `cc` is the SIM's country code, "" when unknown.
pub fn matches(contact: &str, caller: &str, cc: &str) -> bool {
    let (dc, dn) = (digits(contact), digits(caller));
    if dc.is_empty() || dn.is_empty() {
        return false;
    }
    if dc.len() <= 5 || dn.len() <= 5 {
        return dc == dn;
    }
    if let (Some(a), Some(b)) = (international(contact, cc), international(caller, cc)) {
        if a == b {
            return true;
        }
    }
    let (ic, in_) = (is_international(contact), is_international(caller));
    if ic && !in_ {
        // contact +CC…, caller ID national: compare the national digits
        let full = international(contact, cc).unwrap_or_default();
        let nsn = dn.strip_prefix('0').unwrap_or(&dn);
        return nsn.len() >= 7 && full.ends_with(nsn) && (1..=3).contains(&(full.len() - nsn.len()));
    }
    if cc.is_empty() {
        // no SIM country: same last 9+ digits
        let (s, l) = if dc.len() <= dn.len() { (&dc, &dn) } else { (&dn, &dc) };
        return s == l || (s.len() >= 9 && l.ends_with(s.as_str()));
    }
    if !ic && !in_ {
        // both national (e.g. while the SIM country is unknown to the table)
        return dc.trim_start_matches('0') == dn.trim_start_matches('0');
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shared test vectors: the same cases are in dongie-ims known_test.go.
    #[test]
    fn number_matching() {
        // contact with country code, caller ID with or without it
        assert!(matches("+34 600 11 22 33", "600112233", "34"));
        assert!(matches("+34600112233", "+34600112233", "49")); // SIM country doesn't matter
        assert!(matches("+34600112233", "600112233", "49")); // nor for a national caller ID
        assert!(matches("+34600112233", "0034600112233", "34"));
        assert!(matches("+491701234567", "01701234567", "49"));
        assert!(matches("+491701234567", "01701234567", "34")); // German caller ID while on a Spanish SIM
                                                                // contact without country code: only the SIM's country
        assert!(matches("600112233", "+34600112233", "34"));
        assert!(!matches("600112233", "+49600112233", "34"));
        assert!(matches("01701234567", "+491701234567", "49"));
        assert!(!matches("01701234567", "+491701234567", "34"));
        assert!(matches("600112233", "600112233", "34"));
        // Italy keeps the 0, NANP's 1
        assert!(matches("0612345678", "+390612345678", "39"));
        assert!(matches("2025550123", "+12025550123", "1"));
        assert!(matches("12025550123", "+12025550123", "1"));
        // different numbers, short codes
        assert!(!matches("+34600112233", "+34600112234", "34"));
        assert!(!matches("+34600112233", "+49600112233", "34"));
        assert!(matches("22123", "22123", "34"));
        assert!(!matches("1234", "+491234", "49"));
        assert!(!matches("", "", "34"));
        // SIM country unknown: last 9+ digits, as before
        assert!(matches("600112233", "+34600112233", ""));
        assert!(matches("+34600112233", "600112233", ""));
        assert!(!matches("600112233", "600112234", ""));
    }

    #[test]
    fn sim_country() {
        assert_eq!(cc_for_sim("21407"), Some("34"));
        assert_eq!(cc_for_sim("26201"), Some("49"));
        assert_eq!(cc_for_sim("310260"), Some("1"));
        assert_eq!(cc_for_sim("99999"), None);
        assert_eq!(cc_for_sim(""), None);
    }
}
