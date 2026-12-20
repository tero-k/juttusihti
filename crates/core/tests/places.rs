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
