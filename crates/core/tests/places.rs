use juttusihti_core::places;

#[test]
fn finds_countries_by_any_language_name() {
    assert_eq!(places::country_by_name("Ruotsi").unwrap().code, "SE");
    assert_eq!(places::country_by_name("sverige").unwrap().code, "SE");
    assert_eq!(places::country_by_name(" Suomi ").unwrap().code, "FI");
    assert!(places::country_by_name("Oulu").is_none());
}

#[test]
fn finds_countries_by_code_and_qid() {
    assert_eq!(places::country_by_code("fi").unwrap().qid, "Q33");
    assert!(places::country_by_code("XX").is_none());
    assert_eq!(places::country_by_qid("Q34").unwrap().code, "SE");
}

#[test]
fn knows_town_types() {
    assert!(places::is_town_type("Q515"));
    assert!(places::is_town_type("Q532"));
    assert!(!places::is_town_type("Q16970")); // church building
    assert!(!places::is_town_type("Q23397")); // lake
}

#[test]
fn a_label_beats_other_countries_aliases() {
    assert_eq!(places::country_by_name("China").unwrap().code, "CN");
    assert_eq!(places::country_by_name("Kiina").unwrap().code, "CN");
    // "Congo" is the label of CG and only an alias of CD.
    assert_eq!(places::country_by_name("Congo").unwrap().code, "CG");
    assert_eq!(places::country_by_name("Taiwan").unwrap().code, "TW");
}

#[test]
fn ambiguous_names_and_codes_match_no_name() {
    assert!(places::country_by_name("AND").is_none());
    assert!(places::country_by_name("fi").is_none());
}
