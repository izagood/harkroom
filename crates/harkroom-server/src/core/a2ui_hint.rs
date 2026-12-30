//! 에이전트가 보낸 `ui` 의 두 도우미 — 거절할 때 틀린 자리를 짚는 [`schema_hint`] 와, 컴포넌트를 겹쳐 적은 꼴을 펴는 [`flatten_nested`].
//!
//! 받을지 말지는 여기서 정하지 않는다. 판정은 언제나 [`a2ui_check`](super::a2ui_check)이고, 편 뒤에도 처음부터 다시 본다.
//! 안내에는 자리(칸 이름·순번)와 카탈로그가 바라는 것만 적는다 — 보낸 값과 모르는 칸의 이름은 싣지 않는다.
use super::a2ui_check::AGENT_OPTION_LABEL_MAX;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::OnceLock;

fn catalog() -> &'static Value {
    static S: OnceLock<Value> = OnceLock::new();
    S.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../packages/shared/a2ui/catalog.schema.json"
        ))
        .expect("catalog.schema.json")
    })
}

fn resolve(mut s: &'static Value) -> &'static Value {
    for _ in 0..16 {
        let Some(r) = s.get("$ref").and_then(Value::as_str) else {
            break;
        };
        match r.strip_prefix('#').and_then(|p| catalog().pointer(p)) {
            Some(next) => s = next,
            None => break,
        }
    }
    s
}

/// 스키마에 어긋난 첫 자리와 바라는 것(예: `ui[1].updateComponents.components[0].children[0]: expected a string`).
/// 이 파일이 모르는 규칙에 걸렸으면 `None` 이다.
pub fn schema_hint(ui: &Value) -> Option<String> {
    let (path, want) = first_bad(catalog(), ui, "ui").or_else(|| long_option(ui))?;
    Some(format!("{path}: {want}"))
}

type Bad = (String, String);

/// 카탈로그 스키마에는 없고 에이전트가 보낸 그림에만 있는 상한 — ChoicePicker 선택지의 글자 수.
fn long_option(ui: &Value) -> Option<Bad> {
    let comps = ui.pointer("/1/updateComponents/components")?.as_array()?;
    let max = AGENT_OPTION_LABEL_MAX;
    comps.iter().enumerate().find_map(|(i, c)| {
        let options = c.get("options")?.as_array()?;
        let j = options.iter().position(|o| {
            o.get("label")
                .and_then(Value::as_str)
                .is_some_and(|l| l.chars().count() > max)
        })?;
        Some((
            format!("ui[1].updateComponents.components[{i}].options[{j}].label"),
            format!("takes at most {max} character(s)"),
        ))
    })
}

fn names<'a>(it: impl Iterator<Item = &'a Value>) -> String {
    it.map(|v| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
    .collect::<Vec<_>>()
    .join(", ")
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "boolean" => v.is_boolean(),
        "number" => v.is_number(),
        "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.0),
        "null" => v.is_null(),
        _ => true,
    }
}

fn first_bad(s: &'static Value, v: &Value, path: &str) -> Option<Bad> {
    let s = resolve(s);
    let bad = |want: String| Some((path.to_owned(), want));
    if s == &Value::Bool(false) {
        return bad("is not taken here".to_owned());
    }
    if let Some(t) = s.get("type").and_then(Value::as_str)
        && !type_ok(t, v)
    {
        let article = if t.starts_with(['a', 'i', 'o']) {
            "an"
        } else {
            "a"
        };
        return bad(format!("expected {article} {t}"));
    }
    if let Some(c) = s.get("const")
        && c != v
    {
        return bad(format!("must be {c}"));
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array)
        && !e.contains(v)
    {
        return bad(format!("must be one of {}", names(e.iter())));
    }
    match v {
        Value::Object(o) => object_bad(s, o, path),
        Value::Array(a) => array_bad(s, a, path),
        Value::String(x) => string_bad(s, x).and_then(bad),
        Value::Number(n) => number_bad(s, n.as_f64()?).and_then(bad),
        _ => None,
    }
    .or_else(|| combined_bad(s, v, path))
}

fn num(s: &Value, key: &str) -> Option<f64> {
    s.get(key).and_then(Value::as_f64)
}

fn object_bad(s: &'static Value, o: &Map<String, Value>, path: &str) -> Option<Bad> {
    let props = s.get("properties").and_then(Value::as_object);
    for k in s
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let k = k.as_str()?;
        if !o.contains_key(k) {
            return Some((path.to_owned(), format!("missing \"{k}\"")));
        }
    }
    let n = o.len() as f64;
    if let Some(m) = num(s, "minProperties").filter(|m| n < *m) {
        return Some((path.to_owned(), format!("needs at least {m} key(s)")));
    }
    if let Some(m) = num(s, "maxProperties").filter(|m| n > *m) {
        return Some((path.to_owned(), format!("takes at most {m} key(s)")));
    }
    if let Some(rule) = s.get("propertyNames")
        && let Some((_, want)) = o
            .keys()
            .find_map(|k| first_bad(rule, &Value::from(k.as_str()), path))
    {
        return Some((path.to_owned(), format!("a key {want}")));
    }
    // 모르는 칸의 값이 틀렸을 때도 그 칸의 이름은 적지 않는다.
    if let Some(rest) = s.get("additionalProperties").filter(|a| a.is_object())
        && let Some((_, want)) = o
            .iter()
            .filter(|(k, _)| props.is_none_or(|p| !p.contains_key(*k)))
            .find_map(|(_, x)| first_bad(rest, x, path))
    {
        return Some((path.to_owned(), format!("one of its values {want}")));
    }
    if s.get("additionalProperties") == Some(&Value::Bool(false))
        && let Some(props) = props
        && o.keys().any(|k| !props.contains_key(k))
    {
        let known: Vec<&str> = props.keys().map(String::as_str).collect();
        return Some((
            path.to_owned(),
            format!("has a key it does not take (takes {})", known.join(", ")),
        ));
    }
    props?
        .iter()
        .filter_map(|(k, ps)| Some((k, ps, o.get(k)?)))
        .find_map(|(k, ps, x)| first_bad(ps, x, &format!("{path}.{k}")))
}

fn array_bad(s: &'static Value, a: &[Value], path: &str) -> Option<Bad> {
    let n = a.len() as f64;
    if let Some(m) = num(s, "minItems").filter(|m| n < *m) {
        return Some((path.to_owned(), format!("needs at least {m} item(s)")));
    }
    if let Some(m) = num(s, "maxItems").filter(|m| n > *m) {
        return Some((path.to_owned(), format!("takes at most {m} item(s)")));
    }
    let prefix = s.get("prefixItems").and_then(Value::as_array);
    a.iter().enumerate().find_map(|(i, x)| {
        let item = prefix.and_then(|p| p.get(i)).or_else(|| s.get("items"))?;
        first_bad(item, x, &format!("{path}[{i}]"))
    })
}

fn string_bad(s: &'static Value, x: &str) -> Option<String> {
    let n = x.chars().count() as f64;
    if let Some(m) = num(s, "minLength").filter(|m| n < *m) {
        return Some(format!("needs at least {m} character(s)"));
    }
    if let Some(m) = num(s, "maxLength").filter(|m| n > *m) {
        return Some(format!("takes at most {m} character(s)"));
    }
    let p = s.get("pattern").and_then(Value::as_str)?;
    let re = regex::Regex::new(&p.replace(r"\/", "/")).ok()?;
    (!re.is_match(x)).then(|| format!("must match {p}"))
}

fn number_bad(s: &'static Value, n: f64) -> Option<String> {
    if let Some(m) = num(s, "minimum").filter(|m| n < *m) {
        return Some(format!("must be at least {m}"));
    }
    if let Some(m) = num(s, "maximum").filter(|m| n > *m) {
        return Some(format!("must be at most {m}"));
    }
    let m = num(s, "exclusiveMinimum").filter(|m| n <= *m)?;
    Some(format!("must be more than {m}"))
}

fn combined_bad(s: &'static Value, v: &Value, path: &str) -> Option<Bad> {
    for branch in s
        .get("allOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let applies = branch
            .get("if")
            .is_none_or(|cond| first_bad(cond, v, path).is_none());
        let then = branch.get("then").unwrap_or(branch);
        if applies && let Some(b) = first_bad(then, v, path) {
            return Some(b);
        }
    }
    for (key, exactly_one) in [("anyOf", false), ("oneOf", true)] {
        let Some(opts) = s.get(key).and_then(Value::as_array) else {
            continue;
        };
        let fails: Vec<Bad> = opts.iter().filter_map(|o| first_bad(o, v, path)).collect();
        let passed = opts.len() - fails.len();
        if passed == 0 {
            let mut wants: Vec<String> = fails
                .into_iter()
                .map(|(p, w)| match p.strip_prefix(path) {
                    Some("") | None => w,
                    Some(rest) => format!("{rest} {w}"),
                })
                .collect();
            wants.dedup();
            return Some((path.to_owned(), wants.join(", or ")));
        }
        if exactly_one && passed > 1 {
            return Some((
                path.to_owned(),
                "mixes forms that exclude each other".into(),
            ));
        }
    }
    None
}

/// 컴포넌트를 `children`·`child` 안에 통째로 겹쳐 적은 꼴을 카탈로그의 꼴(평평한 목록 + id)로 편다.
/// id 가 없는 겹친 컴포넌트에는 안 쓰인 id 를 붙인다. 겹친 것이 없으면 `None`(그대로 쓴다).
pub fn flatten_nested(ui: &Value) -> Option<Value> {
    let comps = ui
        .pointer("/1/updateComponents/components")?
        .as_array()
        .filter(|cs| cs.iter().any(has_nested))?;
    let mut used = HashSet::new();
    comps.iter().for_each(|c| collect_ids(c, &mut used));
    // 안 쓰인 번호는 앞에서 멈춘 곳부터 찾는다 — 컴포넌트마다 처음부터 다시 세지 않는다.
    let mut fresh = (1usize..)
        .map(|i| format!("auto-{i}"))
        .filter(|id| !used.contains(id));
    let mut out = Vec::new();
    for c in comps {
        hoist(c.clone(), &mut fresh, &mut out);
    }
    let mut flat = ui.clone();
    *flat.pointer_mut("/1/updateComponents/components")? = Value::Array(out);
    Some(flat)
}

/// 겹쳐 적은 컴포넌트인가 — `component` 이름이 있는 객체만 편다. 그 밖의 객체는 검증기가 거절하게 둔다.
fn is_component(v: &Value) -> bool {
    v.get("component").is_some_and(Value::is_string)
}

fn nested(c: &Value) -> impl Iterator<Item = &Value> {
    c.get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .chain(c.get("child"))
        .filter(|v| is_component(v))
}

fn has_nested(c: &Value) -> bool {
    nested(c).next().is_some()
}

fn collect_ids(c: &Value, used: &mut HashSet<String>) {
    if let Some(id) = c.get("id").and_then(Value::as_str) {
        used.insert(id.to_owned());
    }
    nested(c).for_each(|n| collect_ids(n, used));
}

fn hoist(mut c: Value, fresh: &mut impl Iterator<Item = String>, out: &mut Vec<Value>) {
    let mut below = Vec::new();
    let mut lift = |slot: &mut Value| {
        if !is_component(slot) {
            return;
        }
        let mut n = slot.take();
        if n.get("id").is_none() {
            n["id"] = json!(fresh.next().unwrap_or_default());
        }
        *slot = n["id"].clone();
        below.push(n);
    };
    if let Some(a) = c.get_mut("children").and_then(Value::as_array_mut) {
        a.iter_mut().for_each(&mut lift);
    }
    if let Some(one) = c.get_mut("child") {
        lift(one);
    }
    out.push(c);
    for n in below {
        hoist(n, fresh, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::a2ui_check::check_ui;

    fn ui(components: Value) -> Value {
        json!([
            {"version": "1.0", "createSurface": {"surfaceId": "s1", "catalogId": catalog()["$id"]}},
            {"version": "1.0", "updateComponents": {"surfaceId": "s1", "components": components}}
        ])
    }

    fn hint(components: Value) -> String {
        schema_hint(&ui(components)).expect("hint")
    }

    /// 공유 사례 전부 — 스키마로 거절된 것은 자리를 짚고, 받는 것에는 틀린 자리가 없다.
    #[test]
    fn hints_agree_with_the_checker() {
        let table: Value =
            serde_json::from_str(include_str!("../../../../packages/shared/a2ui/cases.json"))
                .unwrap();
        let (mut rejected, mut silent) = (0, Vec::new());
        for c in table["cases"].as_array().unwrap() {
            let hint = schema_hint(&c["ui"]);
            match check_ui(&c["ui"]) {
                Ok(()) => assert_eq!(hint, None, "{}", c["name"]),
                Err(r) if r.code == "schema" => {
                    rejected += 1;
                    if hint.is_none() {
                        silent.push(c["name"].as_str().unwrap());
                    }
                }
                Err(_) => {}
            }
        }
        assert!(rejected > 50, "{rejected}");
        assert!(silent.is_empty(), "{silent:?}");
    }

    #[test]
    fn hints_name_the_place_and_never_the_value() {
        let at = "ui[1].updateComponents.components[0]";
        let secret = "ZZ-original-ZZ";
        let h =
            hint(json!([{"id": "root", "component": "Column", "children": [{"text": secret}]}]));
        assert_eq!(h, format!("{at}.children[0]: expected a string"));
        let h = hint(json!([{"id": "root", "component": "Stat", "label": secret, "value": 3}]));
        assert_eq!(h, format!("{at}.value: expected a string"));
        let h = hint(json!([{"id": "root", "component": "Text", "text": "x", secret: 1}]));
        assert!(
            h.starts_with(&format!("{at}: has a key it does not take (takes ")),
            "{h}"
        );
        assert!(!h.contains(secret), "{h}");
        let h = hint(json!([{"id": "root", "component": secret}]));
        assert!(
            h.starts_with(&format!("{at}.component: must be one of ")),
            "{h}"
        );
        assert!(!h.contains(secret), "{h}");
        let mut no_version = ui(json!([{"id": "root", "component": "Divider"}]));
        no_version[1].as_object_mut().unwrap().remove("version");
        assert_eq!(
            schema_hint(&no_version).unwrap(),
            "ui[1]: missing \"version\""
        );
    }

    #[test]
    fn nested_components_become_a_flat_list() {
        let flat = flatten_nested(&ui(json!([
            {"id": "root", "component": "Column", "children": [
                {"id": "t", "component": "Text", "text": "a"},
                {"component": "Card", "child": {"component": "Text", "text": "b"}},
                "last"
            ]},
            {"id": "last", "component": "Text", "text": "c"}
        ])))
        .unwrap();
        assert_eq!(
            flat[1]["updateComponents"]["components"],
            json!([
                {"id": "root", "component": "Column", "children": ["t", "auto-1", "last"]},
                {"id": "t", "component": "Text", "text": "a"},
                {"id": "auto-1", "component": "Card", "child": "auto-2"},
                {"id": "auto-2", "component": "Text", "text": "b"},
                {"id": "last", "component": "Text", "text": "c"}
            ])
        );
        assert_eq!(check_ui(&flat), Ok(()));
        // 이미 쓰인 번호는 건너뛴다.
        let f = flatten_nested(&ui(json!([
            {"id": "root", "component": "Column", "children": [
                {"component": "Text", "text": "a"},
                {"component": "Text", "text": "b"},
                "auto-1"
            ]},
            {"id": "auto-1", "component": "Text", "text": "c"}
        ])))
        .unwrap();
        assert_eq!(
            f[1]["updateComponents"]["components"][0]["children"],
            json!(["auto-2", "auto-3", "auto-1"])
        );
        assert_eq!(check_ui(&f), Ok(()));
        // 이미 평평하면 손대지 않고, 이름 없는 객체는 펴지 않는다.
        assert_eq!(flatten_nested(&flat), None);
        assert_eq!(
            flatten_nested(&ui(
                json!([{"id": "root", "component": "Column", "children": [{"text": "x"}]}])
            )),
            None
        );
        // 겹쳐 적었어도 검증은 그대로다 — 서버만 쓰는 컴포넌트와 겹친 id 는 거절된다.
        for (child, code) in [
            (
                json!({"component": "GrantButton", "grant": "x"}),
                "unsupported",
            ),
            (
                json!({"id": "root", "component": "Text", "text": "x"}),
                "duplicate_id",
            ),
        ] {
            let f = flatten_nested(&ui(
                json!([{"id": "root", "component": "Column", "children": [child]}]),
            ));
            assert_eq!(check_ui(&f.unwrap()).unwrap_err().code, code);
        }
    }
}
