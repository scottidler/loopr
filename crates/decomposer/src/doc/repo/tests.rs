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
        "shop, the server only",
        "acme/shop, `~/.config/{shop,till}.yml`",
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
    assert_eq!(others("shop, other/till", "acme/shop"), ["other/till"]);
    assert_eq!(others("shop, other/till for the money", "acme/shop"), ["other/till"]);
    assert_eq!(others("shop (the server) + till", "acme/shop"), ["till"]);
    assert_eq!(others("this one and other/till", "acme/shop"), ["other/till"]);
}
