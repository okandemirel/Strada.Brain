//! `agents/autonomy/gate-scope-and-budget.test.ts`, the cases that run `csharp-source` alone.
#![allow(clippy::unwrap_used)]

use sb_codeintel::agents::autonomy::csharp_source::{
    declares_cs_test, is_vendor_path, strip_cs_comments,
};

fn declares(source: &str) -> bool {
    declares_cs_test(&source.encode_utf16().collect::<Vec<_>>()).unwrap()
}

#[test]
fn finds_a_test_in_an_attribute_list_and_not_in_a_comment_or_a_string() {
    assert!(declares("[Timeout(1000), Test] public void A() {}"));
    assert!(declares("[Category(\"x\"), Test] public void A() {}"));
    assert!(declares(
        "[TestCase(new[] { 1, 2 })] public void A(int[] x) {}"
    ));
    assert!(declares(
        "[NUnit.Framework.TestAttribute] public void A() {}"
    ));
    assert!(!declares("// [Test] public void A() {}"));
    assert!(!declares("/* [UnityTest] */ public void A() {}"));
    assert!(!declares("var s = \"[Test]\"; [TestFixture] class F {}"));
}

#[test]
fn ends_interpolated_and_verbatim_strings_where_csharp_ends_them() {
    let source = [
        r#"var a = $"{(ok ? "x" : "y")} // not a comment";"#,
        r#"var b = @$"C:\path\"" // still a string";"#,
        r#"var c = '"'; // a comment"#,
        "class Kept {}",
    ]
    .join("\n");
    let units: Vec<u16> = source.encode_utf16().collect();
    let stripped = strip_cs_comments(&units, false).unwrap().to_string_lossy();
    assert!(stripped.contains("// not a comment"), "{stripped}");
    assert!(stripped.contains("// still a string"), "{stripped}");
    assert!(!stripped.contains("a comment\n"), "{stripped}");
    assert!(stripped.contains("class Kept"));
}

#[test]
fn treats_assets_plugins_and_packages_as_vendor_code_and_nothing_else_under_assets() {
    assert!(is_vendor_path(
        "Assets/Plugins/Vendor/Modules/Net/Scripts/A.cs"
    ));
    assert!(is_vendor_path(
        "C:\\Game\\Library\\PackageCache\\com.unity.ugui\\X.cs"
    ));
    assert!(is_vendor_path("/p/Packages/com.vendor.tool/Runtime/A.cs"));
    assert!(!is_vendor_path("Assets/Game/Packages/Offer.cs"));
    assert!(!is_vendor_path("Assets/Modules/Quarry/Scripts/A.cs"));
}
