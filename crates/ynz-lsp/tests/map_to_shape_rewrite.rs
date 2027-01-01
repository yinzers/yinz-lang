mod harness;
use harness::{HarnessClient, InProcessHarness};
use serde_json::json;

const URI: &str = "file:///map_to_shape_rewrite.ynz";

const PROMOTABLE_SRC: &str = concat!(
    "function entrypoint() -> Nothing {\n",
    "  let scores: Map<String, Int> = { `alice`: 90, `bob`: 85 }\n",
    "  scores[`bob`] = 5\n",
    "  scores.set(`alice`, scores[`bob`].or(0) + 1)\n",
    "  print(scores.get(`alice`).or(0))\n",
    "}\n",
);

const REWRITTEN_SRC: &str = concat!(
    "shape Scores {\n",
    "  alice: Int\n",
    "  bob: Int\n",
    "}\n",
    "\n",
    "function entrypoint() -> Nothing {\n",
    "  let scores: Scores = { alice: 90, bob: 85 }\n",
    "  scores.bob = 5\n",
    "  scores.alice = scores.bob + 1\n",
    "  print(scores.alice)\n",
    "}\n",
);

const KEPT_MAP_SRC: &str = concat!(
    "function entrypoint() -> Nothing {\n",
    "  let scores: Map<String, Int> = { `alice`: 90 }\n",
    "  let key = `alice`\n",
    "  print(scores[key].or(0))\n",
    "}\n",
);

fn open_document(src: &str) -> HarnessClient {
    let client = InProcessHarness::new().start_server();
    client.initialize();
    client.did_open(URI, src);
    client
}

fn map_keyword_position(src: &str) -> (usize, usize) {
    let map_at = src.find("Map<").expect("a Map annotation");
    let line = src[..map_at].matches('\n').count();
    let line_start = src[..map_at].rfind('\n').map_or(0, |newline| newline + 1);
    (line, map_at - line_start)
}

#[test]
fn medium_the_map_keyword_offers_one_action_that_writes_the_shape_everywhere() {
    let client = open_document(PROMOTABLE_SRC);
    let (line, column) = map_keyword_position(PROMOTABLE_SRC);
    let rewrites = client.rewrite_actions_at(URI, line, column);
    assert_eq!(rewrites.len(), 1, "exactly one rewrite at the Map keyword");
    assert_eq!(rewrites[0]["title"], "Write a shape instead of a Map");
    assert!(
        rewrites[0]["edit"]["changes"][URI]
            .as_array()
            .unwrap()
            .len()
            > 1,
        "the rewrite changes the declaration, the annotation, the literal and every use"
    );
    assert_eq!(
        harness::apply_action_edits(PROMOTABLE_SRC, URI, &rewrites[0]),
        REWRITTEN_SRC
    );
}

#[test]
fn medium_a_map_read_with_a_variable_key_gets_no_rewrite() {
    let client = open_document(KEPT_MAP_SRC);
    let (line, column) = map_keyword_position(KEPT_MAP_SRC);
    assert!(client.rewrite_actions_at(URI, line, column).is_empty());
}

#[test]
fn medium_hovering_the_map_keyword_shows_the_registry_text() {
    let client = open_document(PROMOTABLE_SRC);
    let (line, column) = map_keyword_position(PROMOTABLE_SRC);
    let hover = client.request(
        13,
        "textDocument/hover",
        json!({
            "textDocument": { "uri": URI },
            "position": { "line": line, "character": column }
        }),
    );
    let text = hover["contents"]["value"].as_str().unwrap_or_default();
    let entry =
        ynz_registry::muted_hint_domain_lookup("map_to_shape_promotion").expect("registered");
    assert!(
        text.contains(entry.hover_what.expect("a hover WHAT")),
        "hover text: {text}"
    );
}
