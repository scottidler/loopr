use super::others;

#[test]
fn the_same_repo_has_many_spellings() {
    for value in [
        "`acme/shop`",
        "acme/shop (the server only)",
        "https://github.com/acme/shop",
        "git@github.com:acme/shop.git",
        "`~/repos/acme/shop`, files in `src/api`",
        "~/repos/shop",
        "Shop",
        "this one",
        "",
    ] {
        assert_eq!(others(value, "acme/shop"), Vec::<String>::new(), "{value}");
    }
    assert_eq!(others("`acme/shop`", "shop"), Vec::<String>::new());
}

#[test]
fn every_other_repo_is_named() {
    assert_eq!(others("`other/shop`", "acme/shop"), ["other/shop"]);
    assert_eq!(others("shop-api", "acme/shop"), ["shop-api"]);
    assert_eq!(
        others("`acme/shop`, `acme/docs` and `acme/web`", "acme/shop"),
        ["acme/docs", "acme/web"]
    );
}
