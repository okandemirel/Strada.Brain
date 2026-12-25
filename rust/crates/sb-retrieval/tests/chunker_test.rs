//! `src/rag/chunker.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::rag::types::CodeChunk;
use sb_js::JsString;
use sb_retrieval::rag::chunker::{
    BraceRange, MAX_FILE_SIZE, chunk_csharp_file, compute_content_hash, find_brace_range,
};

const SIMPLE: &str = r##"using UnityEngine;

namespace Game.Combat
{
    public class DamageSystem : SystemBase
    {
        private readonly ICombatService _combat;

        public DamageSystem(ICombatService combat)
        {
            _combat = combat;
        }

        public override void OnUpdate(float dt)
        {
            // Apply damage
        }
    }
}"##;
const LARGE: &str = r##"using UnityEngine;
using System.Collections.Generic;

namespace Game.AI
{
    public class EnemyController : MonoBehaviour
    {
        private float _health = 100f;
        private float _speed = 5f;
        private bool _isAlive = true;
        private List<Transform> _waypoints = new List<Transform>();

        public void Initialize(float health, float speed)
        {
            _health = health;
            _speed = speed;
            _isAlive = true;
        }

        public void TakeDamage(float amount)
        {
            if (!_isAlive) return;
            _health -= amount;
            if (_health <= 0f)
            {
                Die();
            }
        }

        public void MoveTo(Vector3 target)
        {
            // Move toward target position at _speed units per second
            var direction = (target - transform.position).normalized;
            transform.position += direction * _speed * Time.deltaTime;
        }

        public void Patrol()
        {
            // Cycle through waypoints in sequence
            foreach (var waypoint in _waypoints)
            {
                MoveTo(waypoint.position);
            }
        }

        private void Die()
        {
            _isAlive = false;
            // Trigger death animation, drop loot, etc.
            gameObject.SetActive(false);
        }

        public bool IsAlive()
        {
            return _isAlive;
        }

        public float GetHealthPercent()
        {
            return _health / 100f;
        }

        public void SetWaypoints(List<Transform> waypoints)
        {
            _waypoints = waypoints ?? new List<Transform>();
        }

        public override string ToString()
        {
            return $"EnemyController(health={_health}, alive={_isAlive})";
        }
    }
}"##;
const STRUCT: &str = r##"using Strada.Core.ECS;

namespace Game.Components
{
    public readonly struct HealthComponent : IComponent
    {
        public readonly float Value;
        public readonly float MaxValue;

        public HealthComponent(float value, float maxValue)
        {
            Value = value;
            MaxValue = maxValue;
        }
    }
}"##;
const USINGS_ONLY: &str = r##"using System;
using System.Collections.Generic;
using UnityEngine;
"##;
const NESTED_BRACES: &str = r##"using System;

namespace Demo
{
    public class Parser
    {
        public string ExtractBlock(string input)
        {
            // This comment has { braces } that should not confuse the parser
            string template = "{ key: \"value\" }";
            string verbatim = @"line1
line2 { still in string }
line3";
            char open = '{';
            char close = '}';
            return template + verbatim;
        }
    }
}"##;

const DAMAGE: &str = "Assets/Combat/DamageSystem.cs";

fn chunks(path: &str, source: &str) -> Vec<CodeChunk> {
    chunk_csharp_file(path, &JsString::from(source)).unwrap()
}

fn kind(chunk: &CodeChunk) -> &str {
    chunk.body.kind.as_str()
}

fn content(chunk: &CodeChunk) -> String {
    chunk.base.content.to_string_lossy()
}

fn named(value: &Option<JsString>) -> String {
    value
        .as_ref()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn ids(chunks: &[CodeChunk]) -> Vec<String> {
    chunks.iter().map(|c| c.base.id.clone()).collect()
}

fn is_hex16(text: &str) -> bool {
    sb_js::len16(text) == 16
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

#[test]
fn chunks_a_simple_file_with_one_class_containing_methods_file_header_class_chunk() {
    let chunks = chunks(DAMAGE, SIMPLE);
    assert!(chunks.len() >= 2);
    let header = chunks.iter().find(|c| kind(c) == "file_header").unwrap();
    assert_eq!(header.body.start_line, 1.0);
    assert!(content(header).contains("using UnityEngine"));
    let class = chunks.iter().find(|c| kind(c) == "class").unwrap();
    assert_eq!(named(&class.body.symbol), "DamageSystem");
    assert_eq!(named(&class.body.namespace), "Game.Combat");
    assert!(content(class).contains("public class DamageSystem"));
}

#[test]
fn chunks_a_large_class_1500_chars_file_header_method_constructor_chunks_no_single_class_chunk() {
    let chunks = chunks("Assets/AI/EnemyController.cs", LARGE);
    assert!(
        !chunks
            .iter()
            .any(|c| kind(c) == "class" && named(&c.body.symbol) == "EnemyController")
    );
    assert!(chunks.iter().any(|c| kind(c) == "file_header"));
    let methods: Vec<&CodeChunk> = chunks.iter().filter(|c| kind(c) == "method").collect();
    assert!(!methods.is_empty());
    for method in &methods {
        assert!(content(method).contains("// File: Assets/AI/EnemyController.cs"));
        assert!(content(method).contains("// Class: EnemyController"));
        assert_eq!(named(&method.body.parent_symbol), "EnemyController");
        assert_eq!(named(&method.body.namespace), "Game.AI");
    }
    let names: Vec<String> = methods.iter().map(|c| named(&c.body.symbol)).collect();
    assert!(names.contains(&"TakeDamage".to_owned()));
    assert!(names.contains(&"MoveTo".to_owned()));
}

#[test]
fn chunks_a_struct_implementing_icomponent_struct_chunk_with_correct_kind() {
    let chunks = chunks("Assets/Components/HealthComponent.cs", STRUCT);
    let found = chunks.iter().find(|c| kind(c) == "struct").unwrap();
    assert_eq!(named(&found.body.symbol), "HealthComponent");
    assert_eq!(named(&found.body.namespace), "Game.Components");
    assert!(content(found).contains("public readonly struct HealthComponent"));
    assert!(content(found).contains("IComponent"));
    assert!(found.body.start_line > 0.0);
    assert!(found.body.end_line >= found.body.start_line);
}

#[test]
fn handles_an_empty_file_returns_empty_array() {
    assert!(chunks("Empty.cs", "").is_empty());
}

#[test]
fn handles_a_whitespace_only_file_returns_empty_array() {
    assert!(chunks("Blank.cs", "   \n\n  \t\n").is_empty());
}

#[test]
fn handles_a_file_with_only_using_statements_produces_a_file_header_chunk() {
    let chunks = chunks("Usings.cs", USINGS_ONLY);
    assert!(!chunks.is_empty());
    let header = chunks.iter().find(|c| kind(c) == "file_header").unwrap();
    assert!(content(header).contains("using System;"));
    assert!(content(header).contains("using UnityEngine;"));
    assert_eq!(header.body.start_line, 1.0);
}

#[test]
fn chunk_ids_are_deterministic() {
    assert_eq!(ids(&chunks(DAMAGE, SIMPLE)), ids(&chunks(DAMAGE, SIMPLE)));
}

#[test]
fn chunk_ids_differ_when_file_path_differs() {
    let first = ids(&chunks("PathA/DamageSystem.cs", SIMPLE));
    let second = ids(&chunks("PathB/DamageSystem.cs", SIMPLE));
    assert!(first.iter().all(|id| !second.contains(id)));
}

#[test]
fn content_hashes_are_deterministic() {
    let first = chunks(DAMAGE, SIMPLE);
    let second = chunks(DAMAGE, SIMPLE);
    for (i, chunk) in first.iter().enumerate() {
        assert_eq!(chunk.base.content_hash, second[i].base.content_hash);
    }
}

#[test]
fn nested_braces_in_strings_and_comments_dont_break_brace_matching() {
    let chunks = chunks("Demo/Parser.cs", NESTED_BRACES);
    assert!(!chunks.is_empty());
    let found: Vec<&CodeChunk> = chunks
        .iter()
        .filter(|c| kind(c) == "class" || kind(c) == "method")
        .collect();
    assert!(!found.is_empty());
    for chunk in found {
        assert!(chunk.body.end_line >= chunk.body.start_line);
    }
}

#[test]
fn returns_empty_array_for_file_exceeding_max_file_size() {
    assert!(chunks("Huge.cs", &"x".repeat(MAX_FILE_SIZE + 1)).is_empty());
}

#[test]
fn each_chunk_has_an_id_of_exactly_16_hex_characters() {
    for chunk in chunks(DAMAGE, SIMPLE) {
        assert!(is_hex16(&chunk.base.id), "{}", chunk.base.id);
    }
}

#[test]
fn each_chunk_has_a_contenthash_of_exactly_16_hex_characters() {
    for chunk in chunks(DAMAGE, SIMPLE) {
        assert!(is_hex16(&chunk.base.content_hash));
    }
}

#[test]
fn all_chunks_have_a_valid_indexedat_timestamp_number_in_ms() {
    let chunks = chunks(DAMAGE, SIMPLE);
    let now = sb_rt::date_now();
    for chunk in chunks {
        assert!(chunk.base.indexed_at > 0.0);
        assert!(chunk.base.indexed_at <= now);
    }
}

#[test]
fn startline_and_endline_are_1_based_and_endline_startline_for_all_chunks() {
    for source in [SIMPLE, LARGE, STRUCT, NESTED_BRACES] {
        for chunk in chunks("Test.cs", source) {
            assert!(chunk.body.start_line >= 1.0);
            assert!(chunk.body.end_line >= chunk.body.start_line);
        }
    }
}

fn brace_range(code: &str) -> Option<BraceRange> {
    find_brace_range(&code.encode_utf16().collect::<Vec<_>>(), 1.0)
}

#[test]
fn returns_start_and_end_line_for_a_simple_block() {
    let range = brace_range("class Foo\n{\n    void Bar() {}\n}\n").unwrap();
    assert_eq!(range.start_line, 2.0);
    assert_eq!(range.end_line, 4.0);
}

#[test]
fn returns_null_for_a_semicolon_terminated_declaration() {
    assert!(brace_range("public abstract void Foo();\n").is_none());
}

#[test]
fn correctly_handles_nested_braces() {
    let code = "void Outer()\n{\n    if (true)\n    {\n        int x = 1;\n    }\n}\n";
    assert_eq!(brace_range(code).unwrap().end_line, 7.0);
}

#[test]
fn ignores_braces_inside_double_quoted_string_literals() {
    let code = "void Foo()\n{\n    string s = \"{ not a brace }\";\n}\n";
    assert_eq!(brace_range(code).unwrap().end_line, 4.0);
}

#[test]
fn ignores_braces_inside_single_line_comments() {
    let code = "void Foo()\n{\n    // { fake open\n    int x = 1;\n}\n";
    assert_eq!(brace_range(code).unwrap().end_line, 5.0);
}

#[test]
fn ignores_braces_inside_block_comments() {
    let code = "void Foo()\n{\n    /* { fake } */\n    int x = 1;\n}\n";
    assert_eq!(brace_range(code).unwrap().end_line, 5.0);
}

#[test]
fn ignores_braces_inside_verbatim_string_literals() {
    let code = "void Foo()\n{\n    string s = @\"{\nstill in string\n}\";\n    int x = 1;\n}\n";
    assert_eq!(brace_range(code).unwrap().end_line, 7.0);
}

fn hash(text: &str) -> String {
    compute_content_hash(&JsString::from(text))
}

#[test]
fn returns_a_16_character_hex_string() {
    assert!(is_hex16(&hash("hello world")));
}

#[test]
fn is_deterministic() {
    assert_eq!(hash("same content"), hash("same content"));
}

#[test]
fn differs_for_different_content() {
    assert_ne!(hash("content A"), hash("content B"));
}

#[test]
fn handles_empty_string() {
    assert!(is_hex16(&hash("")));
}
