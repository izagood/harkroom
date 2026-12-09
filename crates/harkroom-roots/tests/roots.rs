//! 정본(TS) 골든과 같은 답 — `golden/roots.json` 은 `packages/shared/test/protoGolden.test.ts` 가 쓴다.
use harkroom_roots::*;
use serde_json::Value;

fn golden() -> Value {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("golden/roots.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn constants_match_ts() {
    let c = &golden()["constants"];
    assert_eq!(c["indexFile"], OPERATOR_ROOTS_INDEX_FILE);
    assert_eq!(c["socketPathLimitBytes"], SOCKET_PATH_LIMIT_BYTES);
    assert_eq!(c["hashLength"], COMMUNITY_ROOT_HASH_LENGTH);
    assert_eq!(c["hashFallbackLength"], COMMUNITY_ROOT_HASH_FALLBACK_LENGTH);
}

#[test]
fn keys_and_hashes_match_ts() {
    for k in golden()["keys"].as_array().unwrap() {
        let b = k["baseUrl"].as_str().unwrap();
        assert_eq!(community_root_key(b), k["key"].as_str().unwrap(), "{b}");
        assert_eq!(
            community_root_hash(b, 8),
            k["hash8"].as_str().unwrap(),
            "{b}"
        );
        assert_eq!(
            community_root_hash(b, 16),
            k["hash16"].as_str().unwrap(),
            "{b}"
        );
    }
}

#[test]
fn endpoint_paths_match_ts() {
    let g = golden();
    let want: EndpointPaths = serde_json::from_value(g["endpoint"].clone()).unwrap();
    assert_eq!(
        daemon_endpoint_paths("/home/example/.harkroom-agent/c/abcd1234"),
        want
    );
}

#[test]
fn resolve_matches_ts_including_fallback_and_too_long() {
    for c in golden()["resolve"].as_array().unwrap() {
        let index: OperatorRootsIndex = serde_json::from_value(c["index"].clone()).unwrap();
        let got = resolve_community_root(
            c["home"].as_str().unwrap(),
            c["baseUrl"].as_str().unwrap(),
            &index,
        );
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            c["result"],
            "{}",
            c["baseUrl"]
        );
    }
}

#[test]
fn index_file_round_trips() {
    let g = golden();
    let index: OperatorRootsIndex = serde_json::from_value(g["indexSample"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&index).unwrap(), g["indexSample"]);
}

#[test]
fn root_taken_when_both_lengths_are_owned() {
    let home = "/home/example";
    let mut index = OperatorRootsIndex::default();
    let b = "https://busy.example.com";
    for (k, len) in [("https://a.example.com", 8), ("https://b.example.com", 16)] {
        index.communities.insert(
            k.into(),
            OperatorRootEntry {
                root: computed_community_root(home, b, len),
                operator_id: None,
                legacy: None,
            },
        );
    }
    match resolve_community_root(home, b, &index) {
        CommunityRootResolution::Refused(Refusal::RootTaken { taken_by, .. }) => {
            assert_eq!(taken_by, "https://b.example.com")
        }
        other => panic!("{other:?}"),
    }
    assert!(same_root("/a/b/../b/./c", "/a//b/c"));
}

#[test]
fn pipe_name_rules_match_ts() {
    let g = golden();
    let p = &g["pipe"];
    assert_eq!(p["constants"]["head"], PIPE_NAME_HEAD);
    assert_eq!(p["constants"]["namespace"], PIPE_NAMESPACE);
    assert_eq!(p["constants"]["suffixHexLength"], PIPE_SUFFIX_HEX_LENGTH);
    for c in p["prefixes"].as_array().unwrap() {
        assert_eq!(
            pipe_name_prefix(c["sid"].as_str().unwrap(), c["baseUrl"].as_str().unwrap()),
            c["prefix"].as_str().unwrap()
        );
    }
    for c in p["fullNames"].as_array().unwrap() {
        let got = pipe_full_name(c["prefix"].as_str().unwrap(), c["suffix"].as_str().unwrap());
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            c["name"],
            "{}",
            c["suffix"]
        );
    }
    for c in p["nameFiles"].as_array().unwrap() {
        let got = parse_pipe_name_file(
            c["contents"].as_str().unwrap(),
            c["prefix"].as_str().unwrap(),
        );
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            c["name"],
            "{:?}",
            c["contents"]
        );
    }
    let pre = pipe_name_prefix("S-1-5-21-1-2-3-1001", "https://one.example.com");
    assert!(pipe_full_name(&pre, "0123456789abcdef").unwrap().len() < 256);
}

#[test]
fn pipe_prefix_from_root_matches_base_url_prefix() {
    let sid = "S-1-5-21-1-2-3-1001";
    for url in ["https://one.example.com", "https://two.example.com/x"] {
        let want = pipe_name_prefix(sid, url);
        for len in [
            COMMUNITY_ROOT_HASH_LENGTH,
            COMMUNITY_ROOT_HASH_FALLBACK_LENGTH,
        ] {
            let root = computed_community_root("/home/u", url, len);
            assert_eq!(
                pipe_name_prefix_for_root(sid, &root).as_deref(),
                Some(want.as_str())
            );
            let win = root.replace('/', "\\") + "\\";
            assert_eq!(
                pipe_name_prefix_for_root(sid, &win).as_deref(),
                Some(want.as_str())
            );
        }
    }
    for bad in [
        "/home/u/.harkroom-agent/c/ABCDEF12",
        "/x/c/abc",
        "/x/c/0123456789abcdeg",
        "",
    ] {
        assert_eq!(pipe_name_prefix_for_root(sid, bad), None, "{bad}");
    }
}
