//! Check the Omit Trace setting against the bytecode of authored code
//! without debug calls. No string-level rewrite should be involved.

use neoflash_core::{FrameScript, Project, Script, ScriptLanguage, SourceUnit};
use neoflash_export::{
    SwfCompression, SwfPublishOptions, SwfPublishProfile, play_swf_bytes, publish_swf_bytes,
};

fn script_movie(profile: SwfPublishProfile, source: &str, omit_trace: bool) -> Vec<u8> {
    let mut project = Project::blank();
    project.symbols[0].timeline.scripts.push(FrameScript {
        frame: 0,
        layer: None,
        script: Script {
            language: if profile == SwfPublishProfile::FlashPlayer8Avm1 {
                ScriptLanguage::ActionScript2
            } else {
                ScriptLanguage::ActionScript3
            },
            source: source.into(),
        },
    });
    let mut options = SwfPublishOptions::for_profile(profile);
    options.compression = SwfCompression::UncompressedFws;
    options.movie.omit_trace = omit_trace;
    let original = project.clone();
    let bytes = publish_swf_bytes(&project, &options).unwrap().0;
    assert_eq!(project, original);
    bytes
}

const PROFILES: [SwfPublishProfile; 3] = [
    SwfPublishProfile::FlashPlayer8Avm1,
    SwfPublishProfile::FlashPlayer9Avm2,
    SwfPublishProfile::FlashPlayer10Avm2,
];

#[test]
fn omit_trace_removes_global_calls_and_argument_side_effects_only() {
    for profile in PROFILES {
        let verbose = r#"
            var n = 0;
            trace("debug");
            trace(n++);
            function nested() { trace("nested-debug"); }
            nested();
            var value = trace("debug-result");
            var literal = "trace('literal')";
            stop();
        "#;
        let clean = r#"
            var n = 0;
            function nested() { }
            nested();
            var value = undefined;
            var literal = "trace('literal')";
            stop();
        "#;
        let normal = script_movie(profile, verbose, false);
        let release = script_movie(profile, verbose, true);
        let expected = script_movie(profile, clean, false);
        assert!(
            release == expected,
            "{profile:?} differs from explicit removal"
        );
        let before = play_swf_bytes(&normal, 1).unwrap();
        assert_eq!(
            before.trace_output,
            ["debug", "0", "nested-debug", "debug-result"]
        );
        let after = play_swf_bytes(&release, 1).unwrap();
        assert!(after.trace_output.is_empty());
    }
}

#[test]
fn omit_trace_preserves_qualified_methods_and_shadowed_functions() {
    for profile in PROFILES {
        for source in [
            r#"var logger = {trace:function(x){return x;}}; logger.trace("method");"#,
            r#"function trace(v) { return v; } trace("local");"#,
            r#"function f(trace) { function g() { trace("param"); } g(); } f(function(v) {});"#,
            r#"function f() { var trace = function(x){return x;}; trace("variable"); } f();"#,
            r#"this.trace("explicit");"#,
        ] {
            let normal = script_movie(profile, source, false);
            let release = script_movie(profile, source, true);
            assert!(
                normal == release,
                "{profile:?} changed a user call in {source}"
            );
        }
    }
}

#[test]
fn omit_trace_applies_to_class_initializers_and_keeps_user_methods() {
    for profile in PROFILES {
        let mut project = Project::blank();
        let avm1 = profile == SwfPublishProfile::FlashPlayer8Avm1;
        let (language, source) = if avm1 {
            (
                ScriptLanguage::ActionScript2,
                r#"
                class Log {
                    public function trace(x) { return x; }
                    public function Log() { trace("user-call"); }
                }
                class Main extends MovieClip {
                    public function Main() { trace("skip-call"); new Log(); }
                }
            "#,
            )
        } else {
            (
                ScriptLanguage::ActionScript3,
                r#"
                package {
                    import flash.display.MovieClip;
                    public class Main extends MovieClip {
                        public function Main() { trace("skip-call"); new Log(); }
                    }
                }
            "#,
            )
        };
        project.document_class = Some("Main".into());
        project.sources.push(SourceUnit {
            id: "main".into(),
            path: "Main.as".into(),
            language,
            source: source.into(),
        });
        if !avm1 {
            project.sources.push(SourceUnit {
                id: "log".into(),
                path: "Log.as".into(),
                language,
                source: r#"package {
                    public class Log {
                        public function trace(x) { return x; }
                        public function Log() { trace("user-call"); }
                    }
                }"#
                .into(),
            });
        }
        project.upgrade_format_for_features();
        let mut options = SwfPublishOptions::for_profile(profile);
        options.compression = SwfCompression::UncompressedFws;
        for omit in [false, true] {
            options.movie.omit_trace = omit;
            let bytes = publish_swf_bytes(&project, &options).unwrap().0;
            let contains = |s: &str| bytes.windows(s.len()).any(|part| part == s.as_bytes());
            assert_eq!(contains("skip-call"), !omit, "{profile:?}");
            assert!(contains("user-call"), "{profile:?}");
        }
    }
}
