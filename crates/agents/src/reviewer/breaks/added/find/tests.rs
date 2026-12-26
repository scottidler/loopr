use super::*;

/// The full names in `text`, and how many tests have no name.
fn names(path: &str, text: &str) -> (Vec<String>, usize) {
    let found = find(path, text);
    let language = Language::of(path);
    (
        found.tests.iter().map(|t| t.full_name(language)).collect(),
        found.unnamed,
    )
}

fn named(path: &str, text: &str) -> Vec<String> {
    let (names, unnamed) = names(path, text);
    assert_eq!(unnamed, 0);
    names
}

/// Not in here, where `plan-bite` would take its tests for real ones.
const RUST: &str = include_str!("rust.txt");

#[test]
fn rust_tests_with_their_modules() {
    assert_eq!(
        named("src/lib.rs", RUST),
        [
            "plain",
            "tests::attributes",
            "tests::inner::on_one_line",
            "tests::inner::cases",
            "tests::inner::twice",
            "tests::match",
        ]
    );
}

const PYTHON: &str = r#"
import unittest

def test_plain(): pass
async def test_async(): pass
def tested(): pass
def testing(): pass

def helper(
):
    def test_nested(): pass

class TestThings:
    if True:
        def test_method(self): pass
    def testlower(self): pass

class Base(unittest.TestCase):
    def testlower(self):
        """
def test_in_a_string(): pass
        """

class Derived(
    Mixin,
    Base,
):
    class Inner:
        def test_inner(self): pass

    def testCamel(self): pass

def testAfter(): pass
"#;

#[test]
fn python_tests_with_their_classes() {
    assert_eq!(
        named("tests/test_x.py", PYTHON),
        [
            "test_plain",
            "test_async",
            "TestThings::test_method",
            "Base::testlower",
            "Derived::Inner::test_inner",
            "Derived::testCamel",
            "testAfter",
        ]
    );
}

/// pytest does not collect there, and `test_connection` can be a feature.
#[test]
fn a_python_source_file_has_tests_in_test_cases_only() {
    assert_eq!(named("src/db.py", PYTHON), ["Base::testlower", "Derived::testCamel"]);
}

#[test]
fn go_tests_with_their_suites() {
    let text = "
func TestPlain(t *testing.T) {}
func (s *Suite) TestMethod() {}
func Test(t *testing.T) {}
func Testing(t *testing.T) {}
func TestMain(m *testing.M) {}
func helper() {}
/*
func TestCommented(t *testing.T) {}
*/
";
    assert_eq!(named("walk_test.go", text), ["TestPlain", "Suite::TestMethod", "Test"]);
    assert!(named("walk.go", text).is_empty());
}

#[test]
fn javascript_tests_with_their_suites() {
    let text = r#"
describe('walk', () => {
  it("skips 'hidden' files", () => {})
  describe.each([1, 2])(`depth ${n}`, () => {
    test.only('goes \'down\'', async () => { /x/.test('no title') })
  })
})
test.each`a | b
  ${1} | ${2}`('table $a', () => {})
test<Fixture>('typed', () => {})
test.skipIf(isCI())('not in CI', () => {})
test.todo('later')
// it('commented', () => {})
const s = "it('in a string', () => {})"
test.beforeEach(async () => {})
test.describe('group', () => { it('inside', () => {}) })
contest('no', () => {})
"#;
    assert_eq!(
        named("web/walk.test.ts", text),
        [
            "walk > skips 'hidden' files",
            "walk > depth ${n} > goes 'down'",
            "table $a",
            "typed",
            "not in CI",
            "later",
            "group > inside",
        ]
    );
}

#[test]
fn a_javascript_title_that_is_no_plain_string_is_counted() {
    let text = "it(name, () => {})\nit('a' + b, () => {})\nit('', () => {})\nit('named', () => {})\n";
    assert_eq!(names("web/walk.test.ts", text), (vec!["named".to_string()], 3));
    assert_eq!(names("web/walk.ts", text), (vec!["named".to_string()], 0));
}
