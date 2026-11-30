//! 메시지 `ui` 칸(A2UI v1.0 선언형 그림 답) 검증 — harkroom 카탈로그 v2(v1 + Button·ChoicePicker, R5).
//!
//! 계약 원본은 `packages/shared` 에 있다: `a2ui/catalog.schema.json`(모양·상한), `src/a2ui.ts`
//! (`checkUiSize`·`checkUiStructure`), `a2ui/cases.json`(받을 것·거절할 것과 그 코드). 여기는 그 셋을
//! Rust 로 옮긴 것이고, 시험이 **같은 cases.json** 을 돌려 ajv(TS)와 갈라지지 않는지 본다.
//!
//! 순서가 곧 우선순위다: 바이트 상한 → 스키마 → 구조. 첫 위반에서 멈춘다(코드가 하나로 정해지게).
//! 바이트 상한을 먼저 보는 까닭: 스키마의 칸별 상한(컴포넌트 100 × 표 2,400칸 × 500자)을 다 채우면
//! 수십 MB 가 스키마를 통과한다 — 그 크기를 끝까지 걷기 전에 자른다.
//!
//! 스키마는 JSON Schema 검증기 크레이트 대신 손으로 옮겼다(새 의존성 없음). 손 포팅이 스키마와
//! 어긋나는 것은 시험 둘이 잡는다 — cases.json 전부, 그리고 상한 숫자·컴포넌트 목록을 스키마 파일에서
//! 읽어 아래 상수와 대조하는 것.
//!
//! 글자 수(`maxLength`)는 ajv 처럼 유니코드 코드 포인트로 센다(`chars().count()`).

use serde_json::{Map, Value};

/// createSurface 의 catalogId. 식별자일 뿐이라 내려받지 않는다.
pub const CATALOG_ID: &str =
    "https://github.com/izagood/harkroom/blob/main/packages/shared/a2ui/catalog.schema.json";
/// 간격 없는 JSON 의 UTF-8 바이트 상한(shared `A2UI_UI_MAX_BYTES`).
pub const UI_MAX_BYTES: usize = 65_536;
pub const COMPONENTS: [&str; 6] = ["Column", "Text", "Table", "Stat", "Button", "ChoicePicker"];
/// 누르는 컴포넌트(R5). 서버 권한 카드를 대신하지 않고, 누르면 그린 에이전트 턴을 깨울 뿐이다.
pub const ACTION_COMPONENTS: [&str; 2] = ["Button", "ChoicePicker"];
const ROOT_ID: &str = "root";
const MAX_DEPTH: usize = 8;

const ID_MAX: usize = 64;
const COMPONENTS_MAX: usize = 100;
const CHILDREN_MAX: usize = 50;
const TEXT_MAX: usize = 2000;
const SHORT_TEXT_MAX: usize = 200;
const CELL_MAX: usize = 500;
const COLUMNS_MAX: usize = 12;
const ROWS_MAX: usize = 200;
const STAT_VALUE_MAX: usize = 40;
const STAT_UNIT_MAX: usize = 20;
const STAT_DELTA_MAX: usize = 40;
const ACTION_LABEL_MAX: usize = 40;
const ACTION_VALUE_MAX: usize = 32;
const OPTIONS_MIN: usize = 2;
const OPTIONS_MAX: usize = 8;
const ACTIONS_MAX: usize = 10;
const CLICKERS: [&str; 2] = ["thread_viewers", "requester"];

/// 라벨에 못 넣는 글자 — 제어(Cc)·서식(Cf, 폭 없는 글자·bidi 제어)·줄/문단 구분자. shared
/// `A2UI_LABEL_FORBIDDEN` 과 같은 표다(시험이 대조한다). [시작, 끝] 닫힌 구간.
pub const LABEL_FORBIDDEN: [(u32, u32); 23] = [
    (0x0000, 0x001f),
    (0x007f, 0x009f),
    (0x00ad, 0x00ad),
    (0x0600, 0x0605),
    (0x061c, 0x061c),
    (0x06dd, 0x06dd),
    (0x070f, 0x070f),
    (0x0890, 0x0891),
    (0x08e2, 0x08e2),
    (0x180e, 0x180e),
    (0x200b, 0x200f),
    (0x2028, 0x202e),
    (0x2060, 0x2064),
    (0x2066, 0x206f),
    (0xfeff, 0xfeff),
    (0xfff9, 0xfffb),
    (0x110bd, 0x110bd),
    (0x110cd, 0x110cd),
    (0x13430, 0x1343f),
    (0x1bca0, 0x1bca3),
    (0x1d173, 0x1d17a),
    (0xe0001, 0xe0001),
    (0xe0020, 0xe007f),
];

fn has_forbidden_label_char(s: &str) -> bool {
    s.chars().any(|c| {
        let cp = c as u32;
        LABEL_FORBIDDEN.iter().any(|&(a, b)| (a..=b).contains(&cp))
    })
}

/// 거절. `code` 는 shared `UiRejectCode` 와 같은 낱말이다. `id` 는 구조 거절에서 걸린 컴포넌트.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiReject {
    pub code: &'static str,
    pub id: Option<String>,
}

fn reject(code: &'static str) -> UiReject {
    UiReject { code, id: None }
}
fn reject_at(code: &'static str, id: &str) -> UiReject {
    UiReject {
        code,
        id: Some(id.to_string()),
    }
}

/// 그 `ui` 를 싣는 입구가 누르는 컴포넌트(Button·ChoicePicker)를 받는가(R5 security 조건 10).
/// 에이전트의 보통 글(`message.post`)만 받는다. 선택 카드·권한 카드·시스템 줄·그 밖의 입구는 받지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiUse {
    /// `message.post` — 버튼을 실을 수 있다.
    AgentPost,
    /// 그 밖(카드·시스템 줄·앞으로 생길 입구) — 보기 전용 그림만.
    ViewOnly,
}

/// `ui` 한 벌을 본다: 크기 → 스키마 → 구조 → (보기 전용 입구면) 누르는 컴포넌트 거절 `actions_not_allowed`.
pub fn check_ui_for(ui: &Value, usage: UiUse) -> Result<(), UiReject> {
    check_ui(ui)?;
    if usage == UiUse::ViewOnly {
        if let Some(id) = first_action_id(ui) {
            return Err(reject_at("actions_not_allowed", &id));
        }
    }
    Ok(())
}

/// 누르는 컴포넌트가 있으면 그 첫 id. 스키마를 지난 값에 부른다.
pub fn first_action_id(ui: &Value) -> Option<String> {
    ui.get(1)?["updateComponents"]["components"]
        .as_array()?
        .iter()
        .find(|c| {
            c["component"]
                .as_str()
                .is_some_and(|n| ACTION_COMPONENTS.contains(&n))
        })
        .and_then(|c| c["id"].as_str().map(str::to_string))
}

/// `ui` 한 벌을 본다: 크기 → 스키마 → 구조. 어느 입구인지 모르면 [`check_ui_for`] 에 [`UiUse::ViewOnly`] 를 쓴다.
pub fn check_ui(ui: &Value) -> Result<(), UiReject> {
    let bytes = serde_json::to_vec(ui)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if bytes > UI_MAX_BYTES {
        return Err(reject("too_large"));
    }
    if !schema_ok(ui) {
        return Err(reject("schema"));
    }
    check_structure(ui)
}

// ---- 스키마(catalog.schema.json) ----

fn schema_ok(ui: &Value) -> bool {
    let Some(list) = ui.as_array() else {
        return false;
    };
    if list.len() != 2 {
        return false;
    }
    create_surface_ok(&list[0]) && update_components_ok(&list[1])
}

/// 닫힌 객체: 모르는 키가 없고 필수 키가 다 있다.
fn closed<'a>(v: &'a Value, allowed: &[&str], required: &[&str]) -> Option<&'a Map<String, Value>> {
    let o = v.as_object()?;
    if o.keys().any(|k| !allowed.contains(&k.as_str())) {
        return None;
    }
    if required.iter().any(|k| !o.contains_key(*k)) {
        return None;
    }
    Some(o)
}

fn id_ok(v: &Value) -> bool {
    // `^[A-Za-z0-9_-]{1,64}$` — 전부 ASCII 라 바이트 수 = 글자 수.
    v.as_str().is_some_and(|s| {
        (1..=ID_MAX).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn str_len_ok(v: &Value, min: usize, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| (min..=max).contains(&s.chars().count()))
}

fn opt_ok(o: &Map<String, Value>, key: &str, ok: impl Fn(&Value) -> bool) -> bool {
    o.get(key).is_none_or(ok)
}

fn enum_ok(v: &Value, allowed: &[&str]) -> bool {
    v.as_str().is_some_and(|s| allowed.contains(&s))
}

fn version_ok(o: &Map<String, Value>) -> bool {
    o.get("version").and_then(Value::as_str) == Some("1.0")
}

fn create_surface_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["version", "createSurface"],
        &["version", "createSurface"],
    ) else {
        return false;
    };
    if !version_ok(o) {
        return false;
    }
    let Some(cs) = closed(
        &o["createSurface"],
        &["surfaceId", "catalogId"],
        &["surfaceId", "catalogId"],
    ) else {
        return false;
    };
    id_ok(&cs["surfaceId"]) && cs["catalogId"].as_str() == Some(CATALOG_ID)
}

fn update_components_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["version", "updateComponents"],
        &["version", "updateComponents"],
    ) else {
        return false;
    };
    if !version_ok(o) {
        return false;
    }
    let Some(uc) = closed(
        &o["updateComponents"],
        &["surfaceId", "components"],
        &["surfaceId", "components"],
    ) else {
        return false;
    };
    if !id_ok(&uc["surfaceId"]) {
        return false;
    }
    let Some(comps) = uc["components"].as_array() else {
        return false;
    };
    (1..=COMPONENTS_MAX).contains(&comps.len()) && comps.iter().all(component_ok)
}

fn component_ok(v: &Value) -> bool {
    let Some(o) = v.as_object() else { return false };
    if !o.get("id").is_some_and(id_ok) {
        return false;
    }
    match o.get("component").and_then(Value::as_str) {
        Some("Column") => column_ok(v),
        Some("Text") => text_ok(v),
        Some("Table") => table_ok(v),
        Some("Stat") => stat_ok(v),
        Some("Button") => button_ok(v),
        Some("ChoicePicker") => choice_ok(v),
        _ => false,
    }
}

fn column_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "children"],
        &["id", "component", "children"],
    ) else {
        return false;
    };
    o["children"]
        .as_array()
        .is_some_and(|c| (1..=CHILDREN_MAX).contains(&c.len()) && c.iter().all(id_ok))
}

fn text_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "text", "variant"],
        &["id", "component", "text"],
    ) else {
        return false;
    };
    str_len_ok(&o["text"], 1, TEXT_MAX)
        && opt_ok(o, "variant", |x| {
            enum_ok(x, &["heading", "body", "caption"])
        })
}

fn table_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "caption", "columns", "rows"],
        &["id", "component", "columns", "rows"],
    ) else {
        return false;
    };
    let short = |x: &Value| str_len_ok(x, 0, SHORT_TEXT_MAX);
    let cell = |x: &Value| x.is_number() || str_len_ok(x, 0, CELL_MAX);
    let columns_ok = o["columns"]
        .as_array()
        .is_some_and(|c| (1..=COLUMNS_MAX).contains(&c.len()) && c.iter().all(short));
    let rows_ok = o["rows"].as_array().is_some_and(|rows| {
        rows.len() <= ROWS_MAX
            && rows.iter().all(|r| {
                r.as_array()
                    .is_some_and(|cells| cells.len() <= COLUMNS_MAX && cells.iter().all(cell))
            })
    });
    opt_ok(o, "caption", short) && columns_ok && rows_ok
}

fn stat_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &[
            "id",
            "component",
            "label",
            "value",
            "unit",
            "delta",
            "trend",
        ],
        &["id", "component", "label", "value"],
    ) else {
        return false;
    };
    str_len_ok(&o["label"], 0, SHORT_TEXT_MAX)
        && str_len_ok(&o["value"], 1, STAT_VALUE_MAX)
        && opt_ok(o, "unit", |x| str_len_ok(x, 0, STAT_UNIT_MAX))
        && opt_ok(o, "delta", |x| str_len_ok(x, 0, STAT_DELTA_MAX))
        && opt_ok(o, "trend", |x| enum_ok(x, &["up", "down", "flat"]))
}

fn action_label_ok(v: &Value) -> bool {
    str_len_ok(v, 1, ACTION_LABEL_MAX)
}

/// `^[a-z0-9_-]{1,32}$` — ASCII 라 바이트 수 = 글자 수.
fn action_value_ok(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        (1..=ACTION_VALUE_MAX).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    })
}

fn button_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "label", "value", "allowedClickers"],
        &["id", "component", "label", "value"],
    ) else {
        return false;
    };
    action_label_ok(&o["label"])
        && action_value_ok(&o["value"])
        && opt_ok(o, "allowedClickers", |x| enum_ok(x, &CLICKERS))
}

fn choice_ok(v: &Value) -> bool {
    let Some(o) = closed(
        v,
        &["id", "component", "label", "options", "allowedClickers"],
        &["id", "component", "options"],
    ) else {
        return false;
    };
    let option_ok = |x: &Value| {
        closed(x, &["label", "value"], &["label", "value"])
            .is_some_and(|p| action_label_ok(&p["label"]) && action_value_ok(&p["value"]))
    };
    let options_ok = o["options"]
        .as_array()
        .is_some_and(|a| (OPTIONS_MIN..=OPTIONS_MAX).contains(&a.len()) && a.iter().all(option_ok));
    options_ok
        && opt_ok(o, "label", action_label_ok)
        && opt_ok(o, "allowedClickers", |x| enum_ok(x, &CLICKERS))
}

// ---- 구조(shared `checkUiStructure` 와 같은 순서) ----

/// 스키마를 통과한 값에만 부른다.
fn check_structure(ui: &Value) -> Result<(), UiReject> {
    use std::collections::{HashMap, VecDeque};

    let create = &ui[0]["createSurface"];
    let update = &ui[1]["updateComponents"];
    if create["surfaceId"] != update["surfaceId"] {
        return Err(reject("surface_mismatch"));
    }
    let comps: Vec<&Map<String, Value>> = update["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .collect();
    let id_of = |c: &Map<String, Value>| {
        c.get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let children_of = |c: &Map<String, Value>| -> Vec<String> {
        c.get("children")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };

    let mut by_id: HashMap<String, &Map<String, Value>> = HashMap::new();
    for c in &comps {
        let id = id_of(c);
        if by_id.contains_key(&id) {
            return Err(reject_at("duplicate_id", &id));
        }
        by_id.insert(id, c);
    }
    if !by_id.contains_key(ROOT_ID) {
        return Err(reject("no_root"));
    }

    let mut parent_of: HashMap<String, String> = HashMap::new();
    for c in &comps {
        for child in children_of(c) {
            if !by_id.contains_key(&child) {
                return Err(reject_at("unknown_child", &child));
            }
            if child == ROOT_ID {
                return Err(reject_at("root_is_child", &id_of(c)));
            }
            if parent_of.contains_key(&child) {
                return Err(reject_at("shared_child", &child));
            }
            parent_of.insert(child, id_of(c));
        }
    }

    let mut depth_of: HashMap<String, usize> = HashMap::from([(ROOT_ID.to_string(), 1)]);
    let mut queue: VecDeque<String> = VecDeque::from([ROOT_ID.to_string()]);
    while let Some(id) = queue.pop_front() {
        let depth = depth_of[&id];
        if depth > MAX_DEPTH {
            return Err(reject_at("too_deep", &id));
        }
        for child in by_id.get(&id).map(|c| children_of(c)).unwrap_or_default() {
            depth_of.insert(child.clone(), depth + 1);
            queue.push_back(child);
        }
    }
    for c in &comps {
        let id = id_of(c);
        if !depth_of.contains_key(&id) {
            return Err(reject_at("unreachable", &id));
        }
    }

    for c in &comps {
        if c.get("component").and_then(Value::as_str) != Some("Table") {
            continue;
        }
        let width = c
            .get("columns")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let rows = c
            .get("rows")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if rows
            .iter()
            .any(|r| r.as_array().map_or(0, Vec::len) != width)
        {
            return Err(reject_at("table_row_width", &id_of(c)));
        }
    }

    // v2 누르는 컴포넌트(R5). 개수 → 라벨 글자 → 선택지 값 중복 순서(shared 와 같다).
    let is_action = |c: &&&Map<String, Value>| {
        c.get("component")
            .and_then(Value::as_str)
            .is_some_and(|n| ACTION_COMPONENTS.contains(&n))
    };
    let actions: Vec<&&Map<String, Value>> = comps.iter().filter(is_action).collect();
    if actions.len() > ACTIONS_MAX {
        return Err(reject("too_many_actions"));
    }
    let options_of = |c: &Map<String, Value>| -> Vec<Value> {
        c.get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    for c in &actions {
        let mut labels: Vec<String> = c
            .get("label")
            .and_then(Value::as_str)
            .map(str::to_string)
            .into_iter()
            .collect();
        labels.extend(
            options_of(c)
                .iter()
                .filter_map(|o| o["label"].as_str().map(str::to_string)),
        );
        if labels.iter().any(|l| has_forbidden_label_char(l)) {
            return Err(reject_at("label_chars", &id_of(c)));
        }
    }
    for c in &actions {
        let values: Vec<String> = options_of(c)
            .iter()
            .filter_map(|o| o["value"].as_str().map(str::to_string))
            .collect();
        let distinct: std::collections::HashSet<&String> = values.iter().collect();
        if distinct.len() != values.len() {
            return Err(reject_at("duplicate_option", &id_of(c)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASES: &str = include_str!("../../../../packages/shared/a2ui/cases.json");
    const SCHEMA: &str = include_str!("../../../../packages/shared/a2ui/catalog.schema.json");

    /// cases.json 을 그대로 돌린다 — ajv + `checkUiStructure`(TS) 와 같은 판정·같은 코드여야 한다.
    #[test]
    fn cases_json_like_ts() {
        let table: Value = serde_json::from_str(CASES).unwrap();
        assert_eq!(table["catalogId"], CATALOG_ID);
        let cases = table["cases"].as_array().unwrap();
        assert!(cases.len() >= 32, "cases.json shrank: {}", cases.len());
        let mut failed = Vec::new();
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let got = check_ui(&c["ui"]);
            let ok = if c["valid"] == true {
                got.is_ok()
            } else {
                got.as_ref().err().map(|r| r.code) == c["code"].as_str()
            };
            if !ok {
                failed.push(format!(
                    "{name}: want valid={} code={:?}, got {got:?}",
                    c["valid"], c["code"]
                ));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// 손 포팅한 상한·목록이 스키마 파일과 같은지 — 스키마만 고치고 여기를 잊으면 빨개진다.
    #[test]
    fn limits_match_schema_file() {
        let s: Value = serde_json::from_str(SCHEMA).unwrap();
        let d = &s["$defs"];
        let n = |v: &Value| v.as_u64().unwrap() as usize;
        assert_eq!(s["x-harkroom-catalog"]["catalogId"], CATALOG_ID);
        assert_eq!(
            d["createSurfaceMessage"]["properties"]["createSurface"]["properties"]["catalogId"]["const"],
            CATALOG_ID
        );
        let names: Vec<&str> = d["component"]["properties"]["component"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(names, COMPONENTS);
        assert_eq!(d["id"]["pattern"], "^[A-Za-z0-9_-]{1,64}$");
        assert_eq!(n(&d["shortText"]["maxLength"]), SHORT_TEXT_MAX);
        assert_eq!(n(&d["cell"]["oneOf"][0]["maxLength"]), CELL_MAX);
        let uc = &d["updateComponentsMessage"]["properties"]["updateComponents"]["properties"]["components"];
        assert_eq!(n(&uc["maxItems"]), COMPONENTS_MAX);
        assert_eq!(
            n(&d["Column"]["properties"]["children"]["maxItems"]),
            CHILDREN_MAX
        );
        assert_eq!(n(&d["Text"]["properties"]["text"]["maxLength"]), TEXT_MAX);
        assert_eq!(
            n(&d["Table"]["properties"]["columns"]["maxItems"]),
            COLUMNS_MAX
        );
        assert_eq!(n(&d["Table"]["properties"]["rows"]["maxItems"]), ROWS_MAX);
        assert_eq!(
            n(&d["Table"]["properties"]["rows"]["items"]["maxItems"]),
            COLUMNS_MAX
        );
        assert_eq!(
            n(&d["Stat"]["properties"]["value"]["maxLength"]),
            STAT_VALUE_MAX
        );
        assert_eq!(
            n(&d["Stat"]["properties"]["unit"]["maxLength"]),
            STAT_UNIT_MAX
        );
        assert_eq!(
            n(&d["Stat"]["properties"]["delta"]["maxLength"]),
            STAT_DELTA_MAX
        );
        // 닫힌 객체의 키 목록도 대조한다(모르는 속성 거절의 바탕).
        let keys = |name: &str| -> Vec<String> {
            let mut k: Vec<String> = d[name]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            k.sort();
            k
        };
        assert_eq!(keys("Column"), ["children", "component", "id"]);
        assert_eq!(keys("Text"), ["component", "id", "text", "variant"]);
        assert_eq!(
            keys("Table"),
            ["caption", "columns", "component", "id", "rows"]
        );
        assert_eq!(
            keys("Stat"),
            [
                "component",
                "delta",
                "id",
                "label",
                "trend",
                "unit",
                "value"
            ]
        );
    }

    /// v2 누르는 컴포넌트의 키·상한이 스키마와 같고, 라벨 금지 글자 표가 shared 와 같다(R5 security 4·7).
    #[test]
    fn action_defs_match_schema_and_shared() {
        let s: Value = serde_json::from_str(SCHEMA).unwrap();
        let d = &s["$defs"];
        let keys = |name: &str| -> Vec<String> {
            let mut k: Vec<String> = d[name]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            k.sort();
            k
        };
        assert_eq!(
            keys("Button"),
            ["allowedClickers", "component", "id", "label", "value"]
        );
        assert_eq!(
            keys("ChoicePicker"),
            ["allowedClickers", "component", "id", "label", "options"]
        );
        assert_eq!(
            d["actionLabel"]["maxLength"].as_u64(),
            Some(ACTION_LABEL_MAX as u64)
        );
        assert_eq!(d["actionValue"]["pattern"], "^[a-z0-9_-]{1,32}$");
        let opts = &d["ChoicePicker"]["properties"]["options"];
        assert_eq!(opts["minItems"].as_u64(), Some(OPTIONS_MIN as u64));
        assert_eq!(opts["maxItems"].as_u64(), Some(OPTIONS_MAX as u64));
        assert_eq!(d["allowedClickers"]["enum"], serde_json::json!(CLICKERS));
        let ts = include_str!("../../../../packages/shared/src/a2ui.ts");
        assert!(ts.contains(&format!("export const A2UI_MAX_ACTIONS = {ACTIONS_MAX};")));
        for (a, b) in LABEL_FORBIDDEN {
            let line = format!("[0x{a:04x}, 0x{b:04x}],");
            assert!(
                ts.contains(&line),
                "shared A2UI_LABEL_FORBIDDEN lacks {line}"
            );
        }
        assert_eq!(ts.matches("  [0x").count(), LABEL_FORBIDDEN.len());
    }

    /// 보기 전용 입구는 버튼을 받지 않는다(조건 10). 에이전트 글은 받는다.
    #[test]
    fn view_only_use_refuses_actions() {
        let table: Value = serde_json::from_str(CASES).unwrap();
        let case = |n: &str| {
            table["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == n)
                .unwrap()["ui"]
                .clone()
        };
        let button = case("button");
        assert!(check_ui_for(&button, UiUse::AgentPost).is_ok());
        let e = check_ui_for(&button, UiUse::ViewOnly).unwrap_err();
        assert_eq!(
            (e.code, e.id.as_deref()),
            ("actions_not_allowed", Some("b"))
        );
        assert!(check_ui_for(&case("text-only"), UiUse::ViewOnly).is_ok());
        assert_eq!(
            check_ui_for(&case("choice-picker"), UiUse::ViewOnly)
                .unwrap_err()
                .code,
            "actions_not_allowed"
        );
    }

    /// 상한은 shared 와 같은 값이다.
    #[test]
    fn byte_cap_matches_shared() {
        let ts = include_str!("../../../../packages/shared/src/a2ui.ts");
        assert!(ts.contains("export const A2UI_UI_MAX_BYTES = 65_536;"));
        assert_eq!(UI_MAX_BYTES, 65_536);
    }

    /// 글자 수는 코드 포인트로 센다 — 한글·이모지 2,000자는 받고 2,001자는 거절한다.
    #[test]
    fn max_length_counts_code_points() {
        let ui = |text: String| {
            serde_json::json!([
                {"version":"1.0","createSurface":{"surfaceId":"s","catalogId":CATALOG_ID}},
                {"version":"1.0","updateComponents":{"surfaceId":"s","components":[{"id":"root","component":"Text","text":text}]}}
            ])
        };
        assert!(check_ui(&ui("😀".repeat(TEXT_MAX))).is_ok());
        assert_eq!(
            check_ui(&ui("가".repeat(TEXT_MAX + 1))).unwrap_err().code,
            "schema"
        );
    }
}
