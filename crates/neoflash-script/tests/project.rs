use neoflash_core::{Project, ScriptLanguage, SourceUnit};
fn project(sources: &[(&str, &str)]) -> Project {
    let mut project = Project::blank();
    project.format_version = 2;
    project.sources = sources
        .iter()
        .enumerate()
        .map(|(i, (path, source))| SourceUnit {
            id: format!("source-{i}"),
            path: (*path).into(),
            language: ScriptLanguage::ActionScript3,
            source: (*source).into(),
        })
        .collect();
    project
}
#[test]
fn module_resolution_fails_with_original_source_path() {
    // Project-resource includes share one meaningful class/module resolution family.
    let mut included_project = project(&[]);
    included_project.resources = vec![
        neoflash_core::ResourceUnit::from_bytes(
            "include-main",
            "scripts/main.as",
            "text/plain",
            b"#include '../shared.as'\ntrace(answer);",
        )
        .unwrap(),
        neoflash_core::ResourceUnit::from_bytes(
            "include-shared",
            "shared.as",
            "text/plain",
            b"var answer:Number=42;",
        )
        .unwrap(),
        neoflash_core::ResourceUnit::from_bytes(
            "include-cycle",
            "cycle.as",
            "text/plain",
            b"#include 'cycle.as'",
        )
        .unwrap(),
    ];
    let program = neoflash_script::compile_project(&included_project).unwrap();
    let script = |source: &str| neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: source.into(),
    };
    assert!(
        neoflash_script::compile_with_program(&script("#include \"scripts/main.as\""), &program)
            .is_ok()
    );
    for source in [
        "#include \"missing.as\"",
        "#include \"cycle.as\"",
        "#include \"../shared.as\"",
    ] {
        assert!(neoflash_script::compile_with_program(&script(source), &program).is_err());
    }
    for sources in [
        vec![(
            "Main.as",
            "package { import missing.Model; public class Main {} }",
        )],
        vec![
            ("A.as", "package { public class A extends B {} }"),
            ("B.as", "package { public class B extends A {} }"),
        ],
        vec![
            ("A.as", "package { public class A {} }"),
            ("duplicate.as", "package { public class A {} }"),
        ],
    ] {
        #[allow(clippy::err_expect)]
        let errors = neoflash_script::compile_project(&project(&sources))
            .err()
            .expect("must reject");
        assert!(
            errors.iter().all(|e| e.message.contains(".as:")),
            "{errors:?}"
        );
    }
}
#[test]
fn class_syntax_outside_profile_is_never_erased() {
    for source in [
        "package { public class A {public private var secret:int;} }",
        "package { import flash.external.ExternalInterface; public class A extends ExternalInterface {} }",
        "package { import flash.external.ExternalInterface; public class A {public function A(){new ExternalInterface();}} }",
        "package {import flash.media.Video;public class A extends Video {}}",
        "package {import flash.net.NetConnection;public class A extends NetConnection {}}",
        "package {import flash.net.NetStream;public class A extends NetStream {}}",
        "package {import flash.events.NetStatusEvent;public class A extends NetStatusEvent {}}",
        "package {import flash.net.NetStream;public class A {public function A(){new NetStream();}}}",
        "package {import flash.net.NetConnection;public class A {public function A(){new NetConnection(1);}}}",
        "package {import flash.media.Video;public class A {public function A(){new Video(1,2,3);}}}",
        "package { public class A extends Date {} }",
        "package { public class A extends XML {} }",
        "package { public class A extends XMLList {} }",
        "package { public class A extends Namespace {} }",
        "package { public class A extends QName {} }",
        "package { public class A extends Vector {} }",
        "package { import flash.utils.Dictionary; public class A extends Dictionary {} }",
        "package { import flash.geom.Transform; public class A extends Transform {} }",
        "package { import flash.geom.ColorTransform; public class A extends ColorTransform {} }",
        "package { import flash.geom.Transform; public class A {public function A(){new Transform();}} }",
        "package { import flash.display.MovieClip; public class A extends MovieClip {public var transform:Object;} }",
        "package { public class A extends RegExp {} }",
        "package { public class A extends JSON {} }",
        "package { public class A {public function A(){new JSON();}} }",
        "package { public class A {public var json:JSON;} }",
        "package { public class A {public function A(){JSON(3);}} }",
        "package { public class A {public function check(Date:Object):Boolean{return null is Date;}} }",
        "package { public class A { public function get value(arg:int):int{return arg;} } }",
        "package { public class A { public function set value(arg:int):int{return arg;} } }",
        "package { public class A { public function get value():int{return 1;} public function set value(arg:Number):void{} } }",
        "package { public class A { private function get value():int{return 1;} public function set value(next:int):void{} } }",
        "package { public interface A { public function value():int; } }",
        "package { public interface A { function value():int{return 1;} } }",
        "package { public interface A { function A(); } }",
        "package { public interface A { var value:int; } }",
        "package { public class A { public function A(value:int=0,required:int){} } }",
        "package { public class A { public function A(value:int=Number(1)){} } }",
        "package { public class A { public function get value(...items):int{return 1;} } }",
        "package { public class A { public function set value(next:int=1):void{} } }",
        "package { public class A { public function set value(next:int,...items):void{} } }",
        "package { public class A { public function run(value:int,...value):void{} } }",
        "package { public class A implements Missing {} }",
        "package { import flash.display.Bitmap; public class A extends Bitmap {} }",
        "package { import flash.display.Loader; public class A extends Loader {} }",
        "package { import flash.display.LoaderInfo; public class A extends LoaderInfo {} }",
        "package { import flash.display.LoaderInfo; public class A { public function A(){new LoaderInfo();} } }",
        "package { import flash.display.Loader; public class A { public function A(){new Loader(4);} } }",
        "package { public class A { public function A(){var legacy=MovieClipLoader;} } }",
        "package { import flash.text.TextField; public class A extends TextField {} }",
        "package { import flash.media.Sound; public class A extends Sound {} }",
        "package { import flash.media.SoundChannel; public class A extends SoundChannel {} }",
        "package { import flash.media.SoundTransform; public class A extends SoundTransform {} }",
        "package { import flash.media.SoundChannel; public class A { public function A(){new SoundChannel();} } }",
        "package { import flash.text.TextFormat; public class A extends TextFormat {} }",
        "package { import flash.text.TextFormatAlign; public class A extends TextFormatAlign {} }",
        "package { import flash.text.TextFieldType; public class A extends TextFieldType {} }",
        "package { import flash.text.TextFieldType; public class A {public function A(){new TextFieldType();}} }",
        "package { import flash.events.FocusEvent; public class A extends FocusEvent {} }",
        "package { import flash.events.TextEvent; public class A extends TextEvent {} }",
        "package { public class A {public function A(){var legacy=Selection;}} }",
        "package { import flash.text.TextFormatAlign; public class A { public function A(){new TextFormatAlign();} } }",
        "package { import flash.text.TextField; public class A { public function A(){new TextField(4);} } }",
        "package { import flash.display.BitmapData; public class A extends BitmapData {} }",
        "package { import flash.display.PixelSnapping; public class A { public function A(){new PixelSnapping();} } }",
        "package { import flash.display.BitmapDataChannel; public class A extends BitmapDataChannel {} }",
        "package { import flash.display.BitmapDataChannel; public class A { public function A(){new BitmapDataChannel();} } }",
        "package { import flash.display.BlendMode; public class A extends BlendMode {} }",
        "package { import flash.display.BlendMode; public class A { public function A(){new BlendMode();} } }",
        "package { import flash.display.CapsStyle; public class A extends CapsStyle {} }",
        "package { import flash.display.CapsStyle; public class A { public function A(){new CapsStyle();} } }",
        "package { import flash.display.JointStyle; public class A extends JointStyle {} }",
        "package { import flash.display.JointStyle; public class A { public function A(){new JointStyle();} } }",
        "package { import flash.display.LineScaleMode; public class A extends LineScaleMode {} }",
        "package { import flash.display.LineScaleMode; public class A { public function A(){new LineScaleMode();} } }",
        "package { import flash.display.Stage; public class A extends Stage {} }",
        "package { import flash.display.Stage; public class A { public function A(){new Stage();} } }",
        "package { import flash.display.StageScaleMode; public class A extends StageScaleMode {} }",
        "package { import flash.display.StageScaleMode; public class A { public function A(){new StageScaleMode();} } }",
        "package { import flash.display.StageAlign; public class A { public function A(){new StageAlign();} } }",
        "package { import flash.display.StageDisplayState; public class A { public function A(){new StageDisplayState();} } }",
        "package { import flash.display.StageQuality; public class A { public function A(){new StageQuality();} } }",
        "package { import flash.text.TextFieldAutoSize; public class A extends TextFieldAutoSize {} }",
        "package { import flash.text.TextFieldAutoSize; public class A { public function A(){new TextFieldAutoSize();} } }",
        "package { import flash.text.AntiAliasType; public class A { public function A(){new AntiAliasType();} } }",
        "package { import flash.text.GridFitType; public class A { public function A(){new GridFitType();} } }",
        "package { import flash.text.TextLineMetrics; public class A extends TextLineMetrics {} }",
        "package { import flash.text.TextLineMetrics; public class A { public function A(){new TextLineMetrics(1, 2);} } }",
        "package { import flash.ui.Keyboard; public class A extends Keyboard {} }",
        "package { import flash.ui.Keyboard; public class A { public function A(){new Keyboard();} } }",
        "package { import flash.ui.KeyLocation; public class A { public function A(){new KeyLocation();} } }",
        "package { import flash.ui.KeyboardType; public class A { public function A(){new KeyboardType();} } }",
        "package { import flash.ui.Mouse; public class A extends Mouse {} }",
        "package { import flash.ui.Mouse; public class A { public function A(){new Mouse();} } }",
        "package { import flash.ui.MouseCursor; public class A { public function A(){new MouseCursor();} } }",
        "package { import flash.display.PNGEncoderOptions; public class A extends PNGEncoderOptions {} }",
        "package { import flash.display.PNGEncoderOptions; public class A {public function A(){new PNGEncoderOptions(false,true);}} }",
        "package { import flash.net.URLLoader; public class A extends URLLoader {} }",
        "package { import flash.net.SharedObject; public class A extends SharedObject {} }",
        "package { import flash.net.ObjectEncoding; public class A extends ObjectEncoding {} }",
        "package { import flash.net.SharedObjectFlushStatus; public class A extends SharedObjectFlushStatus {} }",
        "package { import flash.net.SharedObject; public class A { public function A(){new SharedObject();} } }",
        "package { import flash.net.ObjectEncoding; public class A { public function A(){new ObjectEncoding();} } }",
        "package { import flash.net.SharedObjectFlushStatus; public class A { public function A(){new SharedObjectFlushStatus();} } }",
        "package { import flash.net.URLVariables; public class A extends URLVariables {} }",
        "package { import flash.events.ProgressEvent; public class A extends ProgressEvent {} }",
        "package { import flash.net.URLRequestMethod; public class A { public function A(){new URLRequestMethod();} } }",
        "package { import flash.net.URLLoaderDataFormat; public class A { public function A(){new URLLoaderDataFormat();} } }",
        "package { import flash.display.MovieClip; public class A extends MovieClip {public var x:Number;} }",
        "package { import flash.display.Shape; public class A extends Shape {public var graphics:Object;} }",
        "package { import flash.display.Sprite; public class A extends Sprite {public function addChild(value:Object):void {}} }",
        "package { import flash.utils.ByteArray; public class A extends ByteArray {} }",
        "package { import flash.utils.Endian; public class A extends Endian {} }",
        "package { import flash.display.Graphics; public class A extends Graphics {} }",
        "package { import flash.display.Graphics; public class A {public function A(){new Graphics();}} }",
        "package { import flash.display.GradientType; public class A extends GradientType {} }",
        "package { import flash.display.GraphicsPathCommand; public class A {public function A(){new GraphicsPathCommand();}} }",
        "package { import flash.display.MovieClip; public class A extends MovieClip {public function beginGradientFill():void{}} }",
        "package { import flash.display.Sprite; public class A extends Sprite {public var mask:Object;} }",
        "package { import flash.display.MovieClip; public class A extends MovieClip {public var loaderInfo:Object;} }",
        "package { import flash.display.MovieClip; public class A extends MovieClip {public var filters:Array;} }",
        "package { import flash.display.Sprite; public class A extends Sprite {public var mouseEnabled:Boolean;} }",
        "package { import flash.display.Sprite; public class A extends Sprite {public function startDrag():void{}} }",
        "package { import flash.filters.BitmapFilter; public class A extends BitmapFilter {} }",
        "package { import flash.filters.BitmapFilterQuality; public class A {public function A(){new BitmapFilterQuality();}} }",
        "package { import flash.filters.BlurFilter; public class A extends BlurFilter {} }",
        "package { import flash.filters.GlowFilter; public class A extends GlowFilter {} }",
        "package { import flash.filters.DropShadowFilter; public class A extends DropShadowFilter {} }",
        "package { import flash.filters.ColorMatrixFilter; public class A extends ColorMatrixFilter {} }",
        "package { import flash.filters.BitmapFilter; public class A {public function A(){new BitmapFilter();}} }",
        "package { import flash.display.Shape; public class A extends Shape {public function get scrollRect():Object{return null;}} }",
        "package { import flash.display.MovieClip; public class A extends MovieClip {public function setMask(value:Object):void{}} }",
        "package { import flash.utils.Endian; public class A {public function A(){new Endian();}} }",
        "package { import flash.utils.ByteArray; public class A {public function A(){new ByteArray(8);}} }",
    ] {
        assert!(
            neoflash_script::compile_project(&project(&[("A.as", source)])).is_err(),
            "{source}"
        );
    }
    let mut legacy = project(&[(
        "A.as",
        "class A { public static var EVEN_DX:Array=[0,1,0,-1,-1,-1]; public var items:Array=[]; public var cfg:Object={ok:1}; }",
    )]);
    legacy.sources[0].language = ScriptLanguage::ActionScript2;
    assert!(
        neoflash_script::compile_project(&legacy).is_ok(),
        "FO-16: AS2 non-scalar static & instance field initializers lower into post-class / constructor prologue setup"
    );
    let as3_const_defaults = project(&[(
        "Mover.as",
        "package { public class Mover { public static const DEFAULT_SPEED:int = 10; private static const ZERO:int = 0; public function Mover(s:int = DEFAULT_SPEED) {} public function step(speed:int = DEFAULT_SPEED, base:int = Mover.ZERO):int { return speed + base; } } }",
    )]);
    assert!(
        neoflash_script::compile_project(&as3_const_defaults).is_ok(),
        "Proposal #4: AS3 class constants resolve in constructor and method parameter defaults"
    );
    let bad_const_default = project(&[(
        "Broken.as",
        "package {\npublic class Broken {\n    public function step(speed:int = MISSING_CONST):int { return speed; }\n}\n}",
    )]);
    let bad_diags = neoflash_script::compile_project(&bad_const_default)
        .expect_err("Proposal #4: unresolved parameter default constant must fail");
    assert_eq!(bad_diags[0].line, 3);
    assert_eq!(bad_diags[0].column, 26);
    legacy.sources[0].source = "package { public class A {} }".into();
    assert!(
        neoflash_script::compile_project(&legacy).is_err(),
        "AS3 package syntax must not be accepted as AS2"
    );
    for source in [
        "class A {public function A(value:Number=0){}}",
        "import flash.external.ExternalInterface;class A extends ExternalInterface {}",
        "import flash.external.ExternalInterface;class A {public function A(){new ExternalInterface();}}",
        "import flash.net.navigateToURL;class A {}",
        "class A {public function run(...values):Void{}}",
        "interface A {function value():Number{return 1;}}",
        "class A {public function A(){new Video();}}",
        "class A {public function A(){new NetConnection(1);}}",
        "class A {public function A(){new NetStream();}}",
        "import flash.net.NetStream;class A {}",
        "class A extends Date {}",
        "import flash.geom.Transform; class A extends Transform {}",
        "import flash.geom.ColorTransform; class A extends ColorTransform {}",
        "class A {public function A(){new RegExp(\"x\");}}",
        "class A {public function A(){JSON.parse(\"{}\");}}",
        "class A {public function get value(arg:Number):Number{return arg;}}",
        "class A extends TextField {}",
        "class A extends TextFormat {}",
        "class A {public function A(){new TextField();}}",
        "class A {public function A(){new Sound(this, 1);}}",
        "class A {public function A(){new MovieClipLoader(this);}}",
        "class A extends MovieClipLoader {}",
        "class A {public function A(){new SharedObject();}}",
        "class A extends SharedObject {}",
        "class A {public function A(){new Selection();}}",
        "class A {public function A(){Selection();}}",
        "class A extends Selection {}",
        "import flash.filters.BitmapFilter; class A extends BitmapFilter {}",
        "import flash.filters.BitmapFilterQuality; class A {}",
        "import flash.filters.BlurFilter; class A extends BlurFilter {}",
        "import flash.filters.BitmapFilter; class A {public function A(){new BitmapFilter();}}",
        "class A extends MovieClip {public var filters:Array;}",
        "import flash.text.TextFieldType; class A {}",
        "import flash.events.FocusEvent; class A {}",
        "import flash.events.TextEvent; class A {}",
        "import flash.net.SharedObject; class A {}",
        "import flash.net.ObjectEncoding; class A {}",
        "import flash.display.Loader; class A {}",
        "import flash.display.LoaderInfo; class A {}",
        "import flash.media.Sound; class A {}",
        "import flash.display.GradientType; class A {}",
        "import flash.display.PNGEncoderOptions; class A {}",
    ] {
        legacy.sources[0].source = source.into();
        assert!(
            neoflash_script::compile_project(&legacy).is_err(),
            "{source}"
        );
    }
    legacy.sources[0].source = "class A {public var images:MovieClipLoader; public var saved:SharedObject; public function A(){images=new MovieClipLoader();saved=SharedObject.getLocal(\"save\");} public function persist(value:Object):Boolean{saved.data.value=value;var size:Number=saved.getSize();return saved.flush();} public function erase():Void{saved.clear();} public function focus(target:TextField):Boolean {Selection.addListener(this);target.type=\"input\";target.maxChars=12;target.restrict=\"A-Z\";Selection.setSelection(1,3);var start:Number=Selection.getBeginIndex();var end:Number=Selection.getEndIndex();var caret:Number=Selection.getCaretIndex();var old:String=Selection.getFocus();target.setSelection(0,1);target.replaceSelectedText(\"A\");Selection.removeListener(this);return Selection.setFocus(target);} public function onSetFocus(old:Object,next:Object):Void{this.saved.data.focus=next!=null;} public function shadow(Selection:Object):String{return Selection.getFocus();} public function load(target:MovieClip):Boolean {images.addListener(this);return images.loadClip(\"image.png\",target);} public function progress(target:MovieClip):Object {return images.getProgress(target);} public function unload(target:MovieClip):Boolean {images.removeListener(this);return images.unloadClip(target);}}".into();
    assert!(neoflash_script::compile_project(&legacy).is_ok());
    legacy.sources[0].source = "dynamic class A {private var stored:Number=1; private static var count:Number=0; public function get value():Number{return stored;} public function set value(next:Number):Void{stored=next;count++;} public static function get changes():Number{return count;} public function exercise():Number{value+=4;return value+changes;}}".into();
    assert!(
        neoflash_script::compile_project(&legacy).is_ok(),
        "AS2 concrete source accessors reuse class descriptors"
    );
    let custom_selection = project(&[
        (
            "Selection.as",
            "package {public class Selection {public function Selection(){} public static function getFocus():String{return \"user\";}}}",
        ),
        (
            "User.as",
            "package {public class User {public function readFocus():String{var value:Selection=new Selection();return Selection.getFocus();}}}",
        ),
    ]);
    let custom_result = neoflash_script::compile_project(&custom_selection);
    assert!(custom_result.is_ok(), "{:?}", custom_result.err());
    let mut custom_selection = custom_selection;
    for source in &mut custom_selection.sources {
        source.language = ScriptLanguage::ActionScript2;
        source.source = source.source.replacen("package {", "", 1);
        source.source.pop();
    }
    let custom_result = neoflash_script::compile_project(&custom_selection);
    assert!(custom_result.is_ok(), "{:?}", custom_result.err());
    legacy.sources[0].source = r#"import flash.filters.BitmapFilter; import flash.filters.BlurFilter; import flash.filters.GlowFilter; import flash.filters.DropShadowFilter; import flash.filters.ColorMatrixFilter;
        class A {public function apply(target:MovieClip):BitmapFilter {
            var blur:BlurFilter=new BlurFilter(4,6,1);var glow:GlowFilter=new GlowFilter(0x336699,.5,4,4,2);
            var shadow:DropShadowFilter=new DropShadowFilter(3,45,0,.5);var matrix:ColorMatrixFilter=new ColorMatrixFilter();
            var base:BitmapFilter=blur.clone();target.filters=[base,glow,shadow,matrix];var copy:Array=target.filters;
            copy[0].blurX=8;target.filters=copy;target.filters=null;return base;
        }}"#.into();
    assert!(neoflash_script::compile_project(&legacy).is_ok());
    legacy.sources[0].source = "import flash.utils.ByteArray; class A {}".into();
    assert!(
        neoflash_script::compile_project(&legacy).is_err(),
        "ByteArray is an AS3 family, not an AS2 import"
    );
    legacy.sources[0].source = "import flash.net.URLLoader; class A {}".into();
    assert!(
        neoflash_script::compile_project(&legacy).is_err(),
        "AS2 uses LoadVars, not the AS3 URLLoader import"
    );
    legacy.sources[0].source = "import flash.display.Bitmap; class A {}".into();
    assert!(
        neoflash_script::compile_project(&legacy).is_err(),
        "AS2 uses MovieClip.attachBitmap, not the AS3 Bitmap constructor"
    );
    legacy.sources[0].source =
        "import flash.display.BitmapData; class A extends BitmapData {}".into();
    assert!(
        neoflash_script::compile_project(&legacy).is_err(),
        "BitmapData native inheritance is not implemented in either dialect"
    );
    let mut mixed = project(&[
        ("A.as", "class A extends B {}"),
        ("B.as", "package {public class B {}}"),
    ]);
    mixed.sources[0].language = ScriptLanguage::ActionScript2;
    assert!(
        neoflash_script::compile_project(&mixed).is_err(),
        "Cross-dialect inheritance requires a deliberate bridge"
    );
    for sources in [
        vec![
            (
                "I.as",
                "package {public interface I {function run(value:int=1):int;}}",
            ),
            (
                "A.as",
                "package {public class A implements I {public function run(value:int):int{return value;}}}",
            ),
        ],
        vec![
            (
                "B.as",
                "package {public class B {public function run(value:int=1):int{return value;}}}",
            ),
            (
                "A.as",
                "package {public class A extends B {public override function run(value:int):int{return value;}}}",
            ),
        ],
        vec![
            (
                "I.as",
                "package {public interface I {function run(...values):int;}}",
            ),
            (
                "A.as",
                "package {public class A implements I {public function run():int{return 0;}}}",
            ),
        ],
        vec![
            (
                "I.as",
                "package { public interface I {function run(value:int):int;} }",
            ),
            (
                "A.as",
                "package {public class A implements I { public function run(value:Number):int{return 1;} }}",
            ),
        ],
        vec![
            (
                "I.as",
                "package { public interface I {function run():int;} }",
            ),
            (
                "A.as",
                "package {public class A implements I { function run():int{return 1;} }}",
            ),
        ],
        vec![
            (
                "I.as",
                "package { public interface I {function get value():int;} }",
            ),
            (
                "A.as",
                "package {public class A implements I { public var value:int; }}",
            ),
        ],
        vec![
            ("I.as", "package { public interface I {} }"),
            ("A.as", "package {public class A extends I {} }"),
        ],
        vec![
            ("I.as", "package { public interface I {} }"),
            (
                "A.as",
                "package {public class A {public function A(){new I();}} }",
            ),
        ],
        vec![
            (
                "I.as",
                "package { public interface I extends J {function get value():int;} }",
            ),
            ("J.as", "package {public interface J extends I {} }"),
        ],
        vec![
            (
                "I.as",
                "package { public interface I {function get value():int;} }",
            ),
            (
                "J.as",
                "package {public interface J extends I {function set value(next:Number):void;} }",
            ),
        ],
        vec![
            (
                "I.as",
                "package { public interface I {function run():int;} }",
            ),
            (
                "J.as",
                "package {public interface J {function run():String;} }",
            ),
            ("K.as", "package {public interface K extends I,J {} }"),
        ],
        vec![
            (
                "B.as",
                "package {public class B {public function get value():int{return 1;}}}",
            ),
            (
                "A.as",
                "package {public class A extends B {public function get value():int{return 2;}}}",
            ),
        ],
    ] {
        let result = neoflash_script::compile_project(&project(&sources));
        assert!(result.is_err(), "unexpected acceptance: {sources:?}");
        assert!(
            result
                .err()
                .unwrap()
                .iter()
                .all(|e| e.message.contains(".as:"))
        );
    }
    // One package/component contract: namespace-separated private fields,
    // protected dispatch, package-private collaborators and deliberate imports.
    let packages = project(&[
        (
            "model/Base.as",
            "package model {public class Base {private var value:int=10; protected var factor:int=2; internal var revision:int=0; public function Base(){} protected function delta():int{return factor;} public final function advance():int{value+=delta();revision++;return value;} public function get total():int{return value;}}}",
        ),
        (
            "model/Derived.as",
            "package model {public final class Derived extends Base {private var value:int=100; public function Derived(){super();} protected override function delta():int{return super.delta()*2;} public function get local():int{return value;} public function ledger():int{return Ledger.read(this);}}}",
        ),
        (
            "model/Ledger.as",
            "package model {class Ledger {internal static function read(value:Base):int{return value.revision;}}}",
        ),
        (
            "data/Record.as",
            "package data {public dynamic class Record {public var title:String; private var secret:int=9; public function get summary():String{return title;}}}",
        ),
        (
            "data/Fixed.as",
            "package data {public class Fixed extends Record {public function Fixed(){super();}}}",
        ),
        (
            "Main.as",
            "package {import model.*;import data.*;public class Main {private var counter:Derived;public function Main(){counter=new Derived();}public function run():int{var record:Record=new Record();record.extra=1;return counter.advance()+counter.local()+counter.ledger();}}}",
        ),
    ]);
    let result = neoflash_script::compile_project(&packages);
    assert!(result.is_ok(), "{:?}", result.err());
    for sources in [
        vec![
            ("Base.as", "package {public final class Base {}}"),
            (
                "Derived.as",
                "package {public class Derived extends Base {}}",
            ),
        ],
        vec![
            (
                "Base.as",
                "package {public class Base {public final function run():int{return 1;}}}",
            ),
            (
                "Derived.as",
                "package {public class Derived extends Base {public override function run():int{return 2;}}}",
            ),
        ],
        vec![
            (
                "Base.as",
                "package {public class Base {protected function run():int{return 1;}}}",
            ),
            (
                "Derived.as",
                "package {public class Derived extends Base {public override function run():int{return 2;}}}",
            ),
        ],
        vec![
            ("model/Hidden.as", "package model {class Hidden {}}"),
            (
                "Main.as",
                "package {import model.Hidden;public class Main {}}",
            ),
        ],
        vec![
            (
                "model/Hidden.as",
                "package model {internal class Hidden {}}",
            ),
            (
                "Main.as",
                "package {public class Main {public var hidden:model.Hidden;}}",
            ),
        ],
        vec![
            (
                "model/deep/Hidden.as",
                "package model.deep {public class Hidden {}}",
            ),
            (
                "Main.as",
                "package {import model.*;public class Main {public var value:Hidden;}}",
            ),
        ],
        vec![
            ("a/Entry.as", "package a {public class Entry {}}"),
            ("b/Entry.as", "package b {public class Entry {}}"),
            (
                "Main.as",
                "package {import a.*;import b.*;public class Main {}}",
            ),
        ],
    ] {
        let result = neoflash_script::compile_project(&project(&sources));
        assert!(
            result.is_err(),
            "unexpected class/package acceptance: {sources:?}"
        );
        assert!(
            result
                .err()
                .unwrap()
                .iter()
                .all(|error| error.message.contains(".as:"))
        );
    }
    let exact_wins = project(&[
        ("a/Entry.as", "package a {public class Entry {}}"),
        ("b/Entry.as", "package b {public class Entry {}}"),
        (
            "Main.as",
            "package {import a.*;import b.*;import a.Entry;public class Main {public var value:Entry;}}",
        ),
    ]);
    assert!(neoflash_script::compile_project(&exact_wins).is_ok());
    let mut legacy_private = project(&[
        (
            "legacy/Base.as",
            "class legacy.Base {private var value:Number=3;private function add():Number{return value+1;}public function Base(){}}",
        ),
        (
            "legacy/Child.as",
            "class legacy.Child extends legacy.Base {public function read():Number{return value+add();}}",
        ),
    ]);
    for source in &mut legacy_private.sources {
        source.language = ScriptLanguage::ActionScript2;
    }
    let legacy_program = neoflash_script::compile_project(&legacy_private)
        .expect("AS2 subclasses inherit private access");
    let mut outside = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: "import legacy.Child;var value:Child=new Child();result=value.value;".into(),
    };
    assert!(neoflash_script::compile_with_program(&outside, &legacy_program).is_err());
    outside.source =
        "import legacy.Child;var value:Child=new Child();result=value[\"value\"];".into();
    assert!(
        neoflash_script::compile_with_program(&outside, &legacy_program).is_ok(),
        "AS2 indexed access remains a runtime public escape"
    );
    let video_project = project(&[(
        "Player.as",
        r#"package {
        import flash.media.Video;import flash.media.SoundTransform;import flash.net.NetConnection;import flash.net.NetStream;import flash.events.NetStatusEvent;
        public class Player {
            public var stream:NetStream;public var video:Video;
            public function Player(){var connection:NetConnection=new NetConnection();connection.connect(null);stream=new NetStream(connection);stream.soundTransform=new SoundTransform(0);stream.client=this;stream.addEventListener(NetStatusEvent.NET_STATUS,onStatus);video=new Video(320,180);video.attachNetStream(stream);}
            public function onStatus(event:NetStatusEvent):void{var code:String=event.info.code;}
            public function onMetaData(info:Object):void{}
            public function run():Boolean{stream.play("media/motion.mp4");stream.pause();stream.seek(2);stream.resume();stream.togglePause();stream.close();video.clear();video.attachNetStream(null);return (stream is NetStream)&&((video as Video)!=null);}
        }}"#,
    )]);
    let video_program = neoflash_script::compile_project(&video_project);
    assert!(video_program.is_ok(), "{:?}", video_program.err());
    let mixer_project = project(&[(
        "Mixer.as",
        "package { import flash.media.SoundMixer; public class Mixer { public function silence():void { SoundMixer.stopAll(); } } }",
    )]);
    let mixer_program = neoflash_script::compile_project(&mixer_project);
    assert!(mixer_program.is_ok(), "{:?}", mixer_program.err());
    let legacy_video=neoflash_core::Script{language:ScriptLanguage::ActionScript2,source:"var connection:NetConnection=new NetConnection();connection.connect(null);var stream:NetStream=new NetStream(connection);placedVideo.attachVideo(stream);stream.onStatus=function(info:Object):Void{result=info.code;};stream.play(\"media/motion.mp4\");stream.pause(true);stream.seek(2);stream.pause(false);stream.close();placedVideo.clear();".into()};
    assert!(neoflash_script::compile(&legacy_video).is_ok());
    let legacy_drag=neoflash_core::Script{language:ScriptLanguage::ActionScript2,source:"card.onPress=function():Void{this.startDrag(false,20,20,250,145);localX=this._xmouse;};card.onReleaseOutside=function():Void{this.stopDrag();hit=this.hitTest(zone);pointHit=this.hitTest(300,200,true);drop=this._droptarget;};card.onRollOver=function():Void{rolls++;};card.onRollOut=function():Void{rolls--;};".into()};
    let drag_code = neoflash_script::compile(&legacy_drag).expect("legacy drag callbacks compile");
    assert!(drag_code.contains("setLegacyCallback"));
    let web_project = project(&[(
        "Web.as",
        r#"package {
        import flash.external.ExternalInterface;import flash.net.navigateToURL;import flash.net.sendToURL;import flash.net.URLRequest;
        public class Web {public function Web(){ExternalInterface.addCallback("echo",echo);}public function echo(value:Object):Object{return value;}
            public function send(request:URLRequest):Object{var local:Function=navigateToURL;local(request,"preview");sendToURL(request);return ExternalInterface.call("Host.reply",{value:7});}
        }}"#,
    )]);
    let web_result = neoflash_script::compile_project(&web_project);
    assert!(web_result.is_ok(), "{:?}", web_result.err());
    let web_program = web_result.unwrap();
    let as3_timeline_nav = neoflash_core::Script {
        language: ScriptLanguage::ActionScript3,
        source: "navigateToURL(new URLRequest(\"mailto:hello@example.org\"), \"_blank\");".into(),
    };
    let as3_nav_code = neoflash_script::compile_with_program(&as3_timeline_nav, &web_program)
        .expect("AS3 timeline navigateToURL auto-imports flash.net");
    assert!(as3_nav_code.contains("\"flash.net.navigateToURL\""));
    assert!(as3_nav_code.contains("\"flash.net.URLRequest\""));
    let legacy_web=neoflash_core::Script{language:ScriptLanguage::ActionScript2,source:"import flash.external.ExternalInterface;function echo(value:Object):Object{return value;}var ok:Boolean=ExternalInterface.addCallback(\"legacy\",this,echo);var reply:Object=ExternalInterface.call(\"Host.reply\",7);getURL(\"/receipt\",\"preview\");this.getURL(\"/receipt\",\"preview\",\"GET\");var form:LoadVars=new LoadVars();form.send(\"/receipt\",\"preview\");".into()};
    let web_code = neoflash_script::compile_with_program(&legacy_web, &web_program)
        .expect("AS2 web interface compiles");
    assert!(web_code.contains("__nfLegacy.ExternalInterface"));
    assert!(web_code.contains("__nfLegacy.getURL.call(__nfFrame"));
    let shadow_web = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: "function getURL(value:String):String{return value;}result=getURL(\"custom\");"
            .into(),
    };
    assert!(
        !neoflash_script::compile(&shadow_web)
            .unwrap()
            .contains("__nfLegacy.getURL")
    );
    let mut shadow_video = project(&[
        (
            "NetConnection.as",
            "class NetConnection {public function NetConnection(value:Number){} public function connect(value:Object):Void{}}",
        ),
        (
            "Use.as",
            "class Use {public function Use(){var connection:NetConnection=new NetConnection(7);connection.connect(null);}}",
        ),
    ]);
    for source in &mut shadow_video.sources {
        source.language = ScriptLanguage::ActionScript2;
    }
    let shadow_video_result = neoflash_script::compile_project(&shadow_video);
    assert!(
        shadow_video_result.is_ok(),
        "{:?}",
        shadow_video_result.err()
    );
    let mut legacy_interfaces = project(&[
        (
            "contracts/Named.as",
            "interface contracts.Named {public function label():String;}",
        ),
        (
            "contracts/Counter.as",
            "interface contracts.Counter extends contracts.Named {function value():Number;}",
        ),
        (
            "contracts/Resettable.as",
            "interface contracts.Resettable {function reset():Void;}",
        ),
        (
            "model/Base.as",
            "class model.Base {public function label():String{return \"counter\";}}",
        ),
        (
            "model/Counter.as",
            "class model.Counter extends model.Base implements contracts.Counter, contracts.Resettable {public function value():Number{return 3;} public function reset():Void{}}",
        ),
    ]);
    for unit in &mut legacy_interfaces.sources {
        unit.language = ScriptLanguage::ActionScript2;
    }
    let linked = neoflash_script::compile_project(&legacy_interfaces)
        .expect("AS2 inherited interfaces reuse the owned linker");
    let legacy_interface_script = neoflash_core::Script {language:ScriptLanguage::ActionScript2,source:"import model.Counter;import contracts.Named;var value:Named=new Counter();result=value.label();".into()};
    assert!(neoflash_script::compile_with_program(&legacy_interface_script, &linked).is_ok());
    for bad in [
        "interface contracts.Named {function get label():String;}",
        "interface contracts.Named {public static function label():String;}",
        "interface contracts.Named {public function label():Number;}",
        "interface contracts.Named {function missing():Void;}",
        "interface contracts.Named {var label:String;}",
    ] {
        legacy_interfaces.sources[0].source = bad.into();
        assert!(
            neoflash_script::compile_project(&legacy_interfaces).is_err(),
            "{bad}"
        );
    }
    let optional_contracts = project(&[
        (
            "I.as",
            "package {public interface I {function run(value:int=1,...values):int;}}",
        ),
        (
            "B.as",
            "package {public class B implements I {public function B(seed:int=0){} public function run(value:int=2,...values):int{return value+values.length;}}}",
        ),
        (
            "A.as",
            "package {public class A extends B {public function A(){super();} public override function run(value:int=3,...values):int{return super.run(value)+values.length;}}}",
        ),
    ]);
    let result = neoflash_script::compile_project(&optional_contracts);
    assert!(
        result.is_ok(),
        "optional contracts permit different default values: {:?}",
        result.err()
    );
}
#[test]
fn linked_classes_are_resolved_before_publication() {
    let mut p = project(&[(
        "Model.as",
        "package model {public class Model { public var value:int; }}",
    )]);
    p.document_class = Some("missing.Main".into());
    assert!(neoflash_script::compile_project(&p).is_err());
    p.document_class = Some("model.Model".into());
    assert!(neoflash_script::compile_project(&p).is_ok());
    p.sources[0].source =
        "package model {public interface Model {function get value():int;}}".into();
    assert!(
        neoflash_script::compile_project(&p).is_err(),
        "An interface cannot be linked as a document class"
    );
    p.document_class = None;
    p.symbols[0].class_name = Some("model.Model".into());
    p.symbols[0].linkage_id = Some("exported-model".into());
    for base in ["flash.display.Shape", "flash.display.Sprite", "Object"] {
        p.sources[0].source = format!("package model {{ public class Model extends {base} {{}} }}");
        assert!(
            neoflash_script::compile_project(&p).is_err(),
            "Exported MovieClip cannot use native base {base}"
        );
    }
    p.sources[0].source =
        r#"package model {
            import flash.display.Graphics;
            import flash.display.GradientType;
            import flash.display.SpreadMethod;
            import flash.display.InterpolationMethod;
            import flash.display.GraphicsPathCommand;
            import flash.display.GraphicsPathWinding;
            import flash.geom.Matrix;
            import flash.geom.Rectangle;
            import flash.display.DisplayObject;
            import flash.display.Loader;
            import flash.display.LoaderInfo;
            import flash.display.BitmapData;
            import flash.display.PNGEncoderOptions;
            import flash.net.URLRequest;
            import flash.net.SharedObject;
            import flash.net.SharedObjectFlushStatus;
            import flash.net.ObjectEncoding;
            import flash.utils.ByteArray;
            import flash.text.TextField;
            import flash.text.TextFieldType;
            import flash.events.TextEvent;
            import flash.events.FocusEvent;
            import flash.filters.BitmapFilter;
            import flash.filters.BitmapFilterQuality;
            import flash.filters.BlurFilter;
            import flash.filters.GlowFilter;
            import flash.filters.DropShadowFilter;
            import flash.filters.ColorMatrixFilter;
            public class Model extends flash.display.MovieClip {
                public function imagePipeline(source:BitmapData):ByteArray {
                    var copy:BitmapData=source.clone();
                    copy.colorTransform(copy.rect,new flash.geom.ColorTransform());
                    copy.applyFilter(source,source.rect,new flash.geom.Point(),new BlurFilter());
                    var affected:Rectangle=copy.generateFilterRect(copy.rect,new BlurFilter());
                    copy.draw(source,new Matrix(),null,"normal",affected,false);
                    var pixels:ByteArray=copy.getPixels(copy.rect);pixels.position=0;
                    copy.setPixels(copy.rect,pixels);pixels.clear();
                    copy.copyPixelsToByteArray(copy.rect,pixels);
                    var options:PNGEncoderOptions=new PNGEncoderOptions(true);
                    return copy.encode(copy.rect,options);
                }
                public var savedFilter:BitmapFilter;
                public function applyFilters():BitmapFilter {
                    var blur:BlurFilter=new BlurFilter(4,6,BitmapFilterQuality.LOW);var glow:GlowFilter=new GlowFilter(0x336699,.5,4,4,2);
                    var shadow:DropShadowFilter=new DropShadowFilter(3,45,0,.5);var matrix:ColorMatrixFilter=new ColorMatrixFilter();
                    var values:Array=matrix.matrix;values[4]=16;matrix.matrix=values;
                    savedFilter=BitmapFilter(blur.clone());filters=[savedFilter,glow,shadow,matrix];
                    var copy:Array=filters;copy[0].blurX=8;filters=copy;filters=null;
                    if (savedFilter is BlurFilter){return savedFilter as BlurFilter;}
                    return null;
                }
                public var input:TextField;
                public var lastInput:TextEvent;
                public var lastFocus:FocusEvent;
                public function setupInput():void {
                    input=new TextField();input.type=TextFieldType.INPUT;
                    input.selectable=true;input.displayAsPassword=false;
                    input.maxChars=12;input.restrict="A-Za-z";
                    input.setSelection(0,0);input.replaceSelectedText("Ada");
                    input.addEventListener(TextEvent.TEXT_INPUT,onInput);
                    input.addEventListener(FocusEvent.FOCUS_IN,onFocus);
                    stage.focus=input;
                }
                public function onInput(event:TextEvent):TextEvent {
                    lastInput=TextEvent(event);if (event.text=="!"){event.preventDefault();}
                    var start:int=input.selectionBeginIndex;var end:int=input.selectionEndIndex;
                    var caret:int=input.caretIndex;
                    if (lastInput is TextEvent){return lastInput as TextEvent;}
                    return new TextEvent(TextEvent.TEXT_INPUT,true,true,"test");
                }
                public function onFocus(event:FocusEvent):FocusEvent {
                    lastFocus=FocusEvent(event);
                    if (lastFocus is FocusEvent){return lastFocus as FocusEvent;}
                    return new FocusEvent(FocusEvent.FOCUS_OUT,true,false,input);
                }
                public var saved:SharedObject;
                public function persist(value:Object):Boolean {
                    SharedObject.defaultObjectEncoding=ObjectEncoding.AMF3;
                    saved=SharedObject.getLocal("compiler-save");
                    var typed:SharedObject=SharedObject(saved);
                    if (!(typed is SharedObject)) {return false;}
                    var bytes:ByteArray=new ByteArray();
                    ByteArray.defaultObjectEncoding=ObjectEncoding.AMF0;
                    bytes.objectEncoding=ObjectEncoding.AMF3;
                    bytes.writeObject(value);bytes.position=0;
                    typed.data.value=bytes.readObject();
                    var result:String=typed.flush();
                    return result==SharedObjectFlushStatus.FLUSHED && (typed as SharedObject)!=null;
                }
                public var imageLoader:Loader;
                public var imageInfo:LoaderInfo;
                public function loadImage(request:URLRequest,bytes:ByteArray):LoaderInfo {
                    imageLoader=new Loader();imageLoader.load(request);imageLoader.close();
                    imageLoader.loadBytes(bytes);
                    imageInfo=LoaderInfo(imageLoader.contentLoaderInfo);
                    imageLoader.unload();
                    if (imageInfo is LoaderInfo) {return imageInfo as LoaderInfo;}
                    return null;
                }
                public function clip(source:DisplayObject,view:Rectangle):Rectangle {
                    mask=source; scrollRect=view;
                    var copy:Rectangle=scrollRect;copy.y+=1;scrollRect=copy;
                    mask=null;scrollRect=null;return copy;
                }
                public function drag(view:Rectangle,target:DisplayObject):Boolean {
                    mouseEnabled=true;mouseChildren=false;buttonMode=true;useHandCursor=true;
                    startDrag(false,view);stopDrag();
                    var local:Number=mouseX+mouseY;
                    return hitTestObject(target)&&hitTestPoint(local,0,true);
                }
                public function paint(source:Graphics):void {
                    var drawing:Graphics=graphics;
                    var box:Matrix=new Matrix(); box.createGradientBox(80,40);
                    drawing.beginGradientFill(GradientType.LINEAR,[0xff0000,0x0000ff],[1,1],[0,255],box,SpreadMethod.PAD,InterpolationMethod.RGB,0);
                    drawing.lineStyle(2); drawing.lineGradientStyle(GradientType.RADIAL,[0,0xffffff],[1,1],[0,255],box);
                    drawing.drawRoundRect(0,0,80,40,8);
                    drawing.drawRoundRectComplex(90,0,80,40,2,4,6,8);
                    var commands:Vector.<int>=Vector.<int>([GraphicsPathCommand.MOVE_TO,GraphicsPathCommand.CUBIC_CURVE_TO]);
                    var values:Vector.<Number>=Vector.<Number>([0,0,10,10,20,10,30,0]);
                    drawing.drawPath(commands,values,GraphicsPathWinding.NON_ZERO);
                    drawing.cubicCurveTo(35,0,40,10,45,0);drawing.endFill();
                    drawing.copyFrom(source);
                }
            }
        }"#.into();
    assert!(neoflash_script::compile_project(&p).is_ok());
}

#[test]
fn as2_initclip_intrinsic_legacy_statements_and_video_types_compile_and_diagnose() {
    let mut intrinsic_proj = project(&[
        (
            "ext/IWidget.as",
            "intrinsic interface ext.IWidget { function render():String; }",
        ),
        (
            "ext/Widget.as",
            "import ext.IWidget; intrinsic class ext.Widget implements IWidget { public var label:String; public static var version:Number; public function Widget(name:String); public function render():String; public function get count():Number; public function set count(v:Number):Void; public static function create(name:String):Widget; }",
        ),
        (
            "app/Screen.as",
            "import ext.Widget; import flash.display.BitmapData; import flash.geom.Matrix; class app.Screen extends MovieClip { public var playerView:Video; public function drawTile(bmp:BitmapData, m:Matrix):String { this.beginBitmapFill(bmp, m, false, true); this.lineTo(10, 10); this.endFill(); if (Accessibility.isActive()) { Accessibility.updateProperties(); } playerView.deblocking = 2; var w:Widget = Widget.create(\"ok\"); w.count = 3; return w.render(); } }",
        ),
    ]);
    for source in &mut intrinsic_proj.sources {
        source.language = ScriptLanguage::ActionScript2;
    }
    intrinsic_proj.symbols[0].timeline.scripts = vec![neoflash_core::FrameScript {
        layer: None,
        frame: 0,
        script: neoflash_core::Script {
            language: ScriptLanguage::ActionScript2,
            source: [
                "#initclip 20",
                "trace(\"init-order-20\");",
                "#endinitclip",
                "#initclip",
                "trace(\"init-order-0\");",
                "#endinitclip",
                "#initclip 5",
                "trace(\"init-order-5\");",
                "#endinitclip",
                "tellTarget(\"/child\") { gotoAndStop(1); }",
                "ifFrameLoaded(1) { call(\"setup\"); }",
                "ifFrameLoaded(\"Scene 1\", \"ready\") { var rootRef:MovieClip = _level0; var missing:Object = _level1; }",
            ]
            .join("\n"),
        },
    }];
    let compiled = neoflash_script::compile_project(&intrinsic_proj);
    assert!(compiled.is_ok(), "{:?}", compiled.err());
    let output = compiled.unwrap();
    let idx0 = output.code.find("init-order-0").unwrap();
    let idx5 = output.code.find("init-order-5").unwrap();
    let idx20 = output.code.find("init-order-20").unwrap();
    assert!(
        idx0 < idx5 && idx5 < idx20,
        "unordered #initclip must register before ordered blocks in ascending order"
    );
    let frame_compiled = neoflash_script::compile_with_program(
        &intrinsic_proj.symbols[0].timeline.scripts[0].script,
        &output,
    );
    assert!(frame_compiled.is_ok(), "{:?}", frame_compiled.err());

    // Invalid intrinsic declarations and AS3 intrinsic rejection.
    let as3_intrinsic = project(&[(
        "Widget.as",
        "package { public intrinsic class Widget { public function Widget(); } }",
    )]);
    assert!(neoflash_script::compile_project(&as3_intrinsic).is_err());

    for bad_intrinsic in [
        "intrinsic class Bad { public var x:Number = 1; }",
        "intrinsic class Bad { public function run():Void {} }",
        "intrinsic class Bad { public function get v():Number { return 1; } }",
    ] {
        let mut bad = project(&[("Bad.as", bad_intrinsic)]);
        bad.sources[0].language = ScriptLanguage::ActionScript2;
        assert!(
            neoflash_script::compile_project(&bad).is_err(),
            "{bad_intrinsic}"
        );
    }

    // Invalid #initclip / #endinitclip / _level assignments.
    for (lang, bad_frame) in [
        (ScriptLanguage::ActionScript2, "#endinitclip"),
        (ScriptLanguage::ActionScript2, "#initclip\ntrace(1);"),
        (
            ScriptLanguage::ActionScript2,
            "#initclip\n#initclip\n#endinitclip\n#endinitclip",
        ),
        (
            ScriptLanguage::ActionScript2,
            "function f():Void { #initclip\n#endinitclip }",
        ),
        (
            ScriptLanguage::ActionScript3,
            "#initclip\ntrace(1);\n#endinitclip",
        ),
        (ScriptLanguage::ActionScript2, "_level0 = this;"),
        (ScriptLanguage::ActionScript2, "_level2 = this;"),
    ] {
        let script = neoflash_core::Script {
            language: lang,
            source: bad_frame.into(),
        };
        assert!(neoflash_script::compile(&script).is_err(), "{bad_frame}");
    }
}

#[test]
fn as2_services_xmlsocket_globals_and_geometry_compile_and_diagnose() {
    let mut proj = project(&[(
        "app/ServicesCheck.as",
        r#"import flash.geom.ColorTransform;
import flash.geom.Matrix;
import flash.geom.Point;
import flash.geom.Rectangle;
import flash.geom.Transform;
import flash.net.FileReference;

class app.ServicesCheck extends MovieClip {
    public function verify():Void {
        var sock:XMLSocket = new XMLSocket();
        var isXml:Boolean = (sock instanceof XMLSocket);
        if (!isXml) return;
        sock.timeout = 5000;
        sock.onConnect = function(ok:Boolean):Void {};
        sock.onClose = function():Void {};
        sock.onData = function(src:String):Void {};
        sock.onXML = function(doc:XML):Void {};
        sock.connect("localhost", 8080);
        sock.send("<ping/>");
        sock.close();

        var link:String = asfunction("onLink", "ok");
        var mm:String = MMExecute("fl.trace('noop')");
        fscommand("ping", "1");
        getURL(link);
        loadMovie("card.png", this);
        unloadMovie(this);
        loadMovieNum("card.png", 0);
        unloadMovieNum(0);
        print(this, "bmovie");
        printAsBitmap(this, "bmax");
        printNum(0, "bframe");
        printAsBitmapNum(0, "bmovie");
        var fnRef:Function = asfunction;

        var cam:Camera = Camera.get();
        cam.setQuality(32768, 80);
        cam.setKeyFrameInterval(12);
        cam.setLoopback(true);
        var mic:Microphone = Microphone.get();
        mic.setCodec("Speex");
        mic.setEncodeQuality(8);
        mic.setFramesPerPacket(1);

        System.onStatus = function(info:Object):Void {};
        System.setClipboard("hello");
        System.showSettings(2);
        System.security.allowDomain("example.com");
        System.security.allowInsecureDomain("legacy.example.com");
        System.security.loadPolicyFile("https://example.com/crossdomain.xml");
        System.IME.setEnabled(true);
        System.IME.setConversionMode(System.IME.JAPANESE_HIRAGANA);
        System.IME.setCompositionString("ka");
        System.IME.doConversion();
        var imeMode:String = System.IME.getConversionMode();
        var imeOn:Boolean = System.IME.getEnabled();

        var lc:LocalConnection = new LocalConnection();
        lc.allowDomain = function(d:String):Boolean { return true; };
        lc.allowInsecureDomain = function(d:String):Boolean { return false; };

        var fr:FileReference = new FileReference();
        var cd:Date = fr.creationDate;
        var cr:String = fr.creator;

        var nc:NetConnection = new NetConnection();
        nc.connect(null);
        var proto:String = nc.protocol;
        var ns:NetStream = new NetStream(nc);
        ns.maxPauseBufferTime = 45;
        var delay:Number = ns.liveDelay;
        var info:Object = ns.getInfo();
        ns.play2({streamName: "clip.mp4"});
        ns.attachAudio(mic);
        ns.attachVideo(cam, 0);
        ns.publish("feed", "live");
        ns.send("onTextData", {text: "hi"});

        var rso:SharedObject = SharedObject.getRemote("room", "https://example.com/fms", false);
        rso.connect(nc);
        rso.setFps(15);
        rso.send("chat", "hi");
        rso.close();

        var p:Point = Point.polar(5, 0);
        var r1:Rectangle = new Rectangle(0, 0, 20, 20);
        var r2:Rectangle = new Rectangle(2, 2, 5, 5);
        var inside:Boolean = r1.containsRectangle(r2);
        var m:Matrix = new Matrix();
        m.createGradientBox(100, 50, 0, 10, 20);
        var ct:ColorTransform = new ColorTransform();
        ct.rgb = 0x336699;
        var tr:Transform = this.transform;
        tr.matrix = m;
        tr.colorTransform = ct;
        trace(fnRef("cb") + mm + imeMode + imeOn + proto + delay + inside + p.x + String(cd) + String(cr) + String(info));
    }
}"#,
    )]);
    proj.sources[0].language = ScriptLanguage::ActionScript2;
    let compiled = neoflash_script::compile_project(&proj);
    assert!(compiled.is_ok(), "{:?}", compiled.err());
    let program = compiled.unwrap();

    let frame = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: r#"var s:XMLSocket = new XMLSocket();
var fn1:Function = fscommand;
var fn2:Function = loadMovie;
var fn3:Function = printAsBitmapNum;
fn1("ping", "ok");
trace(asfunction("go", "1") + MMExecute("noop") + s.timeout + String(fn2) + String(fn3));"#
            .into(),
    };
    let compiled_frame = neoflash_script::compile_with_program(&frame, &program);
    assert!(compiled_frame.is_ok(), "{:?}", compiled_frame.err());

    let bad_xml_ctor = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: "var s:XMLSocket = new XMLSocket(\"localhost\");".into(),
    };
    assert!(neoflash_script::compile(&bad_xml_ctor).is_err());

    let as3_xml_ctor = neoflash_core::Script {
        language: ScriptLanguage::ActionScript3,
        source: "var s = new XMLSocket();".into(),
    };
    assert!(neoflash_script::compile(&as3_xml_ctor).is_err());
}

#[test]
fn built_in_interfaces_interactive_object_font_subclasses_and_custom_namespaces_validate() {
    let valid = project(&[
        (
            "EventBus.as",
            "package app {
                import flash.display.Sprite;
                import flash.events.Event;
                import flash.events.EventDispatcher;
                import flash.events.IEventDispatcher;
                public class EventBus implements IEventDispatcher {
                    private var inner:EventDispatcher = new EventDispatcher();
                    public function addEventListener(type:String, listener:Function, useCapture:Boolean = false, priority:int = 0, useWeakReference:Boolean = false):void {
                        inner.addEventListener(type, listener, useCapture, priority, useWeakReference);
                    }
                    public function dispatchEvent(event:Event):Boolean { return inner.dispatchEvent(event); }
                    public function hasEventListener(type:String):Boolean { return inner.hasEventListener(type); }
                    public function removeEventListener(type:String, listener:Function, useCapture:Boolean = false):void {
                        inner.removeEventListener(type, listener, useCapture);
                    }
                    public function willTrigger(type:String):Boolean { return inner.willTrigger(type); }
                }
            }",
        ),
        (
            "SpriteBus.as",
            "package app {
                import flash.display.Sprite;
                import flash.events.IEventDispatcher;
                public class SpriteBus extends Sprite implements IEventDispatcher {}
            }",
        ),
        (
            "BinaryCodec.as",
            "package app {
                import flash.utils.ByteArray;
                import flash.utils.IDataInput;
                import flash.utils.IDataOutput;
                public class BinaryCodec implements IDataInput, IDataOutput {
                    private var buf:ByteArray = new ByteArray();
                    public function get bytesAvailable():uint { return buf.bytesAvailable; }
                    public function get endian():String { return buf.endian; }
                    public function set endian(value:String):void { buf.endian = value; }
                    public function get objectEncoding():uint { return buf.objectEncoding; }
                    public function set objectEncoding(value:uint):void { buf.objectEncoding = value; }
                    public function readBoolean():Boolean { return buf.readBoolean(); }
                    public function readByte():int { return buf.readByte(); }
                    public function readBytes(bytes:ByteArray, offset:uint = 0, length:uint = 0):void { buf.readBytes(bytes, offset, length); }
                    public function readDouble():Number { return buf.readDouble(); }
                    public function readFloat():Number { return buf.readFloat(); }
                    public function readInt():int { return buf.readInt(); }
                    public function readMultiByte(length:uint, charSet:String):String { return buf.readMultiByte(length, charSet); }
                    public function readObject():* { return buf.readObject(); }
                    public function readShort():int { return buf.readShort(); }
                    public function readUTF():String { return buf.readUTF(); }
                    public function readUTFBytes(length:uint):String { return buf.readUTFBytes(length); }
                    public function readUnsignedByte():uint { return buf.readUnsignedByte(); }
                    public function readUnsignedInt():uint { return buf.readUnsignedInt(); }
                    public function readUnsignedShort():uint { return buf.readUnsignedShort(); }
                    public function writeBoolean(value:Boolean):void { buf.writeBoolean(value); }
                    public function writeByte(value:int):void { buf.writeByte(value); }
                    public function writeBytes(bytes:ByteArray, offset:uint = 0, length:uint = 0):void { buf.writeBytes(bytes, offset, length); }
                    public function writeDouble(value:Number):void { buf.writeDouble(value); }
                    public function writeFloat(value:Number):void { buf.writeFloat(value); }
                    public function writeInt(value:int):void { buf.writeInt(value); }
                    public function writeMultiByte(value:String, charSet:String):void { buf.writeMultiByte(value, charSet); }
                    public function writeObject(object:*):void { buf.writeObject(object); }
                    public function writeShort(value:int):void { buf.writeShort(value); }
                    public function writeUTF(value:String):void { buf.writeUTF(value); }
                    public function writeUTFBytes(value:String):void { buf.writeUTFBytes(value); }
                    public function writeUnsignedInt(value:uint):void { buf.writeUnsignedInt(value); }
                }
            }",
        ),
        (
            "EmbeddedSans.as",
            "package app {
                import flash.text.Font;
                public class EmbeddedSans extends Font {
                    public function EmbeddedSans() { super(); }
                }
            }",
        ),
    ]);
    let compiled = neoflash_script::compile_project(&valid);
    assert!(compiled.is_ok(), "{:?}", compiled.err());

    for invalid_source in [
        "package { import flash.events.IEventDispatcher; public class BadBus implements IEventDispatcher {} }",
        "package { import flash.utils.IDataInput; public class BadReader implements IDataInput {} }",
        "package { import flash.utils.IDataOutput; public class BadWriter implements IDataOutput {} }",
        "package { import flash.display.InteractiveObject; public class BadInteractive extends InteractiveObject {} }",
        "package { import flash.text.FontStyle; public class BadFontStyle extends FontStyle {} }",
        "package { import flash.display.JPEGEncoderOptions; public class BadJpeg extends JPEGEncoderOptions {} }",
        "package { import flash.utils.CompressionAlgorithm; public class BadComp extends CompressionAlgorithm {} }",
        "package { public class BadNs { unknown_ns function push():void {} } }",
    ] {
        let bad = project(&[("Bad.as", invalid_source)]);
        assert!(
            neoflash_script::compile_project(&bad).is_err(),
            "expected diagnostic for: {invalid_source}"
        );
    }
}

#[test]
fn as3_timeline_frame_scripts_auto_import_flash_packages_while_classes_require_explicit_imports() {
    let empty_proj = project(&[]);
    let program = neoflash_script::compile_project(&empty_proj).expect("empty AS3 project");
    let frame_script = neoflash_core::Script {
        language: ScriptLanguage::ActionScript3,
        source: "var clock:Timer = new Timer(250, 2); function onClick(e:MouseEvent):void { trace(e.type, getTimer()); } clock.addEventListener(TimerEvent.TIMER, function(ev:TimerEvent):void { var pt:Point = new Point(1, 2); trace(pt.x); });".into(),
    };
    let compiled = neoflash_script::compile_with_program(&frame_script, &program);
    assert!(compiled.is_ok(), "{:?}", compiled.err());

    // Top-level project classes and explicit imports override implicit flash.* frame auto-imports.
    let custom_timer_proj = project(&[(
        "Timer.as",
        "package { public class Timer { public var label:String = 'custom'; public function Timer() {} } }",
    )]);
    let custom_program =
        neoflash_script::compile_project(&custom_timer_proj).expect("top-level Timer class");
    let override_frame = neoflash_core::Script {
        language: ScriptLanguage::ActionScript3,
        source: "var t:Timer = new Timer(); trace(t.label);".into(),
    };
    assert!(neoflash_script::compile_with_program(&override_frame, &custom_program).is_ok());

    // External .as class units still require explicit imports for flash.* types.
    let unimported_class = project(&[(
        "Broken.as",
        "package app { public class Broken { public function handle(e:MouseEvent):void {} } }",
    )]);
    assert!(neoflash_script::compile_project(&unimported_class).is_err());
}

#[test]
fn actionscript1_project_compilation_operators_events_and_diagnostics() {
    use neoflash_core::{FrameScript, ResourceUnit, Script, Symbol, SymbolKind};

    let mut proj = Project::blank();
    proj.format_version = 5;
    let empty_timeline = proj.symbols[0].timeline.clone();
    proj.resources = vec![
        ResourceUnit::from_bytes(
            "inc-helper",
            "as1/helper.as",
            "text/plain",
            b"function makeSeed(baseVal) { var LOCALVAL = baseVal + 5; return localval; }",
        )
        .unwrap(),
    ];
    proj.sources = vec![SourceUnit {
        id: "as2-helper".into(),
        path: "Helper2.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "class Helper2 { public static function ping():Number { return 7; } }".into(),
    }];
    let mut widget_sym = Symbol {
        id: "widget-sym".into(),
        name: "WidgetSym".into(),
        kind: SymbolKind::MovieClip,
        linkage_id: Some("WidgetLink".into()),
        class_name: None,
        folder: String::new(),
        timeline: empty_timeline.clone(),
    };
    widget_sym.timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript1,
            source: "#initclip\n#include 'as1/helper.as'\nfunction BaseWidget(seed) { this.count = MAKESeed(seed); }\nBaseWidget.prototype.bump = function(delta) { this.COUNT = this.count + DELTA; return this.count; };\nfunction SubWidget(seed) { super(seed); }\nSubWidget.prototype = new BaseWidget(0);\nSubWidget.prototype.bump = function(delta) { return super.BUMP(delta) + 1; };\n_global.SubWidget = SubWidget;\n_global.BaseWidget = BaseWidget;\nObject.registerClass('WidgetLink', SubWidget);\n#endinitclip\nstop();"
                .into(),
        },
    });
    proj.symbols.push(widget_sym);

    let program = match neoflash_script::compile_project(&proj) {
        Ok(p) => p,
        Err(diags) => panic!("AS1 + AS2 project failed to compile: {diags:?}"),
    };
    assert!(
        program.code.contains("const __nfLegacyCase = true;"),
        "AS1 #initclip must preserve case-insensitive runtime flag"
    );

    let frame_source = r#"
        #include "as1/helper.as"
        var addItem = "item";
        var equal = "eq-ok";
        var note = 3;
        var order = 4;
        var andGate = true;
        var banner = addItem add ":" add equal;
        var check = (banner eq "item:eq-ok") and (banner ne "bad") and ("a" lt "b") and ("b" gt "a")
            and ("a" le "a") and ("b" ge "b") and (not false or false) and (note <> order);
        var snd0 = new Sound();
        var snd1 = new Sound(this);
        var inst = new SubWidget(10);
        var okType = (inst instanceof SubWidget) and (inst instanceof BaseWidget);
        var stepped = inst.BUMP(2);
        setProperty("/child", _X, 24);
        setProperty("/child", _ALPHA, 80);
        var curX = getProperty("/child", _x);
        var curFrame = getProperty("", _CURRENTFRAME);
        var mousePos = getProperty("", _xmouse) + getProperty("", _ymouse);
        tellTarget("/child") {
            set(":score", 99);
            var s = eval(":score");
            setProperty("", _y, s);
            duplicateMovieClip("sub", "copy", 4);
            removeMovieClip("copy");
            GOTOANDSTOP(1);
        }
    "#;
    let compiled_frame = neoflash_script::compile_with_program(
        &Script {
            language: ScriptLanguage::ActionScript1,
            source: frame_source.into(),
        },
        &program,
    )
    .expect("AS1 frame script compiles with #include, Flash 4 ops, props, tellTarget, Sound, OOP");
    assert!(compiled_frame.starts_with("const __nfLegacyCase = true;\n"));

    // All 15 special keyPress tokens + single character + chained onClipEvent/on blocks.
    let all_keys = [
        "<Left>",
        "<Right>",
        "<Up>",
        "<Down>",
        "<Enter>",
        "<Space>",
        "<Tab>",
        "<Escape>",
        "<Backspace>",
        "<Delete>",
        "<Home>",
        "<End>",
        "<PageUp>",
        "<PageDown>",
        "<Insert>",
        "a",
        "7",
    ];
    let mut object_source = String::from(
        "onClipEvent(load) { this.ready = 1; }\n\
         onClipEvent(LOAD) { this.ready = this.READY + 1; }\n\
         onClipEvent(keyDown) { this.kd = Key.getCode(); }\n\
         onClipEvent(keyUp) { this.ku = Key.getCode(); }\n\
         onClipEvent(data) { this.gotData = true; }\n\
         on(press, release, keyPress \"<Enter>\") { play(); }\n",
    );
    for token in all_keys {
        object_source.push_str(&format!("on(KEYPRESS \"{token}\") {{ stop(); }}\n"));
    }
    let compiled_obj = neoflash_script::compile_with_program(
        &Script {
            language: ScriptLanguage::ActionScript1,
            source: object_source,
        },
        &program,
    )
    .expect("AS1 object script with all legacy clip/button/keyPress events compiles");
    assert!(compiled_obj.contains("addLegacyEvent"));

    // AS1 SourceUnit is rejected with ActionScript1 diagnostic language.
    let mut bad_unit_proj = Project::blank();
    bad_unit_proj.format_version = 5;
    bad_unit_proj.sources.push(SourceUnit {
        id: "as1-unit".into(),
        path: "Legacy.as".into(),
        language: ScriptLanguage::ActionScript1,
        source: "function Legacy() {}".into(),
    });
    let Err(unit_diags) = neoflash_script::compile_project(&bad_unit_proj) else {
        panic!("expected AS1 SourceUnit rejection");
    };
    assert_eq!(unit_diags[0].language, ScriptLanguage::ActionScript1);

    // Bad #initclip in AS1 reports ActionScript1 diagnostic language.
    let mut bad_init_proj = Project::blank();
    bad_init_proj.format_version = 5;
    let mut bad_sym = Symbol {
        id: "bad-sym".into(),
        name: "BadSym".into(),
        kind: SymbolKind::MovieClip,
        linkage_id: None,
        class_name: None,
        folder: String::new(),
        timeline: empty_timeline,
    };
    bad_sym.timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript1,
            source: "#initclip\nclass NotAllowedInAs1 {}\n#endinitclip".into(),
        },
    });
    bad_init_proj.symbols.push(bad_sym);
    let Err(init_diags) = neoflash_script::compile_project(&bad_init_proj) else {
        panic!("expected AS1 #initclip class rejection");
    };
    assert_eq!(init_diags[0].language, ScriptLanguage::ActionScript1);

    // AS2/AS3 declarations, missing #include, and malformed on(keyPress) in AS1 report ActionScript1.
    for rejected in [
        "class Widget {}",
        "interface IWidget {}",
        "package { }",
        "import flash.geom.Point;\nvar x = 1;",
        "#include \"missing_as1_file.as\"",
        "on(keyPress) { stop(); }",
        "on(keyPress, \"a\") { stop(); }",
        "on(keyPress \"\") { stop(); }",
        "on(keyPress \"ab\") { stop(); }",
        "on(keyPress \"<Bogus>\") { stop(); }",
        "var s = new Sound(this, 2);",
    ] {
        let diags = neoflash_script::compile_with_program(
            &Script {
                language: ScriptLanguage::ActionScript1,
                source: rejected.into(),
            },
            &program,
        )
        .expect_err(rejected);
        assert_eq!(
            diags[0].language,
            ScriptLanguage::ActionScript1,
            "diagnostic for `{rejected}` must report ActionScript1: {diags:?}"
        );
    }
}

#[test]
fn as2_batch4_load_bitmap_instanceof_xml_text_and_boxing_compile_in_classes_and_frames() {
    let mut proj = Project::blank();
    proj.format_version = 3;
    proj.resources = vec![
        neoflash_core::ResourceUnit::from_bytes(
            "inc-batch4",
            "inc/helper.as",
            "text/plain",
            b"var includedValue:Number = 77;",
        )
        .unwrap(),
    ];
    proj.sources = vec![SourceUnit {
        id: "as2-batch4-class".into(),
        path: "app/Batch4Probe.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "import flash.display.BitmapData;
class app.Batch4Probe {
    public static function check(root:MovieClip):Boolean {
        var bmp:BitmapData = BitmapData.loadBitmap(\"HeroBitmap\");
        var boxedN:Object = new Number(255);
        var boxedS:Object = new String(\"hi\");
        var boxedB:Object = new Boolean(true);
        var doc:XML = new XML(\"<root><item/></root>\");
        var node:XMLNode = doc.firstChild;
        var fmt:TextFormat = new TextFormat(\"Arial\", 14, 0x112233);
        var ext:Object = fmt.getTextExtent(\"NeoFlash\", 120);
        var sheet:TextField.StyleSheet = new TextField.StyleSheet();
        sheet.parseCSS(\"p { color: #ff0000; }\");
        var names:Array = sheet.getStyleNames();
        var tf:TextField = root.createTextField(\"probeTf\", 90, 0, 0, 120, 30);
        tf.replaceSel(\"abc\");
        var depth:Number = tf.getDepth();
        tf.removeTextField();
        var snap:TextSnapshot = root.getTextSnapshot();
        doc.send(\"https://app.example.test/xml\");
        var lv:LoadVars = new LoadVars();
        lv.send(\"https://app.example.test/form\", \"_blank\", \"POST\");
        return (bmp instanceof BitmapData)
            && (boxedN instanceof Number)
            && (boxedS instanceof String)
            && (boxedB instanceof Boolean)
            && (doc instanceof XML)
            && (node instanceof XMLNode)
            && (fmt instanceof TextFormat)
            && (sheet instanceof TextField.StyleSheet)
            && (snap instanceof TextSnapshot)
            && ext.width >= 0
            && names.length == 1
            && depth == 90;
    }
}"
        .into(),
    }];
    let program = neoflash_script::compile_project(&proj).expect("AS2 Batch 4 project");
    let frame = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: "#include \"inc/helper.as\"
var sheet:TextField.StyleSheet = new TextField.StyleSheet();
var doc:XML = new XML(\"<a/>\");
var node:XMLNode = doc.firstChild;
var ok:Boolean = (new Number(7) instanceof Number)
    && (new String(\"x\") instanceof String)
    && (new Boolean(false) instanceof Boolean)
    && (node instanceof XMLNode)
    && (sheet instanceof TextField.StyleSheet)
    && (this instanceof MovieClip)
    && (255).toString(16) == \"ff\"
    && includedValue == 77;"
            .into(),
    };
    let compiled_frame = neoflash_script::compile_with_program(&frame, &program);
    assert!(compiled_frame.is_ok(), "{:?}", compiled_frame.err());
    let standalone = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: "var s:TextField.StyleSheet = new TextField.StyleSheet();
var n:XMLNode = new XMLNode(1, \"tag\");
var checks:Array = [s instanceof TextField.StyleSheet, n instanceof XMLNode, new Number(3) instanceof Number];"
            .into(),
    };
    assert!(neoflash_script::compile(&standalone).is_ok());
}

#[test]
fn as1_and_as2_delete_identifier_class_casts_and_deep_else_if_compile_and_validate() {
    let mut proj = Project::blank();
    proj.format_version = 5;
    proj.sources = vec![
        SourceUnit {
            id: "as2-iface".into(),
            path: "app/ITagged.as".into(),
            language: ScriptLanguage::ActionScript2,
            source: "interface app.ITagged { function tag():String; }".into(),
        },
        SourceUnit {
            id: "as2-base".into(),
            path: "app/BaseItem.as".into(),
            language: ScriptLanguage::ActionScript2,
            source: "import app.ITagged;
class app.BaseItem implements ITagged {
    public function BaseItem() {}
    public function tag():String { return \"base\"; }
}"
            .into(),
        },
        SourceUnit {
            id: "as2-sub".into(),
            path: "app/SubItem.as".into(),
            language: ScriptLanguage::ActionScript2,
            source: "import app.BaseItem;
import app.ITagged;
import flash.geom.Point;
class app.SubItem extends BaseItem {
    public function SubItem() { super(); }
    public static function check(v:Object, clip:Object, localParam:Number):Boolean {
        var localVar:Number = 10;
        var delLocal:Boolean = delete localVar;
        var delParam:Boolean = delete localParam;
        var asBase:BaseItem = BaseItem(v);
        var asQual:app.BaseItem = app.BaseItem(v);
        var asSub:SubItem = SubItem(v);
        var asIface:ITagged = ITagged(v);
        var asPt:Point = Point(v);
        var asMc:MovieClip = MovieClip(clip);
        var asTf:TextField = TextField(clip);
        var asSheet:TextField.StyleSheet = TextField.StyleSheet(v);
        var asXml:XML = XML(v);
        var asNode:XMLNode = XMLNode(v);
        var asSnd:Sound = Sound(v);
        return !delLocal && !delParam && asBase != null && asQual != null && asSub != null && asIface != null && asPt == null && asMc != null && asTf == null && asSheet == null && asXml == null && asNode == null && asSnd == null;
    }
}"
            .into(),
        },
    ];
    let program = neoflash_script::compile_project(&proj).expect("AS2 cast + delete project");
    let mut ladder =
        String::from("var branch = 88;\nvar picked = -1;\nif (branch == 0) { picked = 0; }");
    for i in 1..100 {
        ladder.push_str(&format!(" else if (branch == {i}) {{ picked = {i}; }}"));
    }
    ladder.push_str(" else { picked = 999; }\n");
    let as2_frame = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: format!(
            "import app.SubItem;
import app.BaseItem;
import app.ITagged;
import flash.geom.Point;
{ladder}
dynTimelineVar = 42;
var localKeep:Number = 7;
var delDyn:Boolean = delete dynTimelineVar;
var delLocal:Boolean = delete localKeep;
var delThis:Boolean = delete this;
var item:Object = new SubItem();
var castSub:SubItem = SubItem(item);
var castBase:BaseItem = BaseItem(item);
var castIface:ITagged = ITagged(item);
var castFail:Point = Point(item);
var castMc:MovieClip = MovieClip(this);
var castXml:XML = XML(new XML(\"<x/>\"));
var castNode:XMLNode = XMLNode(castXml.firstChild);"
        ),
    };
    let compiled_as2 = neoflash_script::compile_with_program(&as2_frame, &program);
    assert!(compiled_as2.is_ok(), "{:?}", compiled_as2.err());

    let as1_frame = neoflash_core::Script {
        language: ScriptLanguage::ActionScript1,
        source: format!(
            "{ladder}
tempScore = 100;
var localScore = 50;
deletedTemp = delete TEMPSCORE;
deletedLocal = delete localScore;"
        ),
    };
    assert!(neoflash_script::compile_with_program(&as1_frame, &program).is_ok());

    for bad_cast in [
        "import app.SubItem; var x = SubItem();",
        "import app.SubItem; var x = SubItem(1, 2);",
        "var x = MovieClip();",
        "var x = MovieClip(this, 2);",
    ] {
        let script = neoflash_core::Script {
            language: ScriptLanguage::ActionScript2,
            source: bad_cast.into(),
        };
        assert!(
            neoflash_script::compile_with_program(&script, &program).is_err(),
            "expected arity error for `{bad_cast}`"
        );
    }
}

#[test]
fn flash_mx_prototype_super_with_closures_computed_methods_and_includes_compile() {
    let mut proj = Project::blank();
    proj.format_version = 5;
    proj.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "inc-cr",
            "Table.as",
            "text/x-actionscript",
            b"\xEF\xBB\xBFfunction Cell(v) {\r  var v = v;\r  this.value = v;\r}\rfunction Table(c) {\r  this.cell = new Cell(c);\r}\r",
        )
        .unwrap(),
    );

    let mut nested_else =
        String::from("var code = 50;\nvar hit = -1;\nif (code == 0) { hit = 0; }");
    for i in 1..80 {
        nested_else.push_str(&format!(" else {{\n  if (code == {i}) {{ hit = {i}; }}"));
    }
    for _ in 1..80 {
        nested_else.push_str("\n}");
    }

    let as2_frame = neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: format!(
            "#include \"table.as\"\r\
             #include \"NetServices.as\"\r\
             #include \"NetDebug.as\"\r\
             function Organism(alive) {{\n\
                 this.alive = alive;\n\
             }}\n\
             Organism.prototype.eat = function(food) {{\n\
                 this.lastFood = food;\n\
             }};\n\
             function Mammal() {{\n\
                 super(true);\n\
             }}\n\
             Mammal.prototype = new Organism();\n\
             Mammal.prototype.eat = function() {{\n\
                 super.eat(\"grass\");\n\
             }};\n\
             var m = new Mammal();\n\
             m.eat();\n\
             var t = new Table(42);\n\
             var method = \"eat\";\n\
             m[method]();\n\
             with (this) {{\n\
                 submitBtn.onRelease = function() {{\n\
                     var chosen = eval(\"item1\");\n\
                     set(\"statusText\", chosen);\n\
                 }};\n\
             }}\n\
             {nested_else}\n"
        ),
    };
    proj.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 0,
            script: as2_frame.clone(),
        });

    let program = neoflash_script::compile_project(&proj).expect("Flash MX AS2 project compiles");
    let compiled_as2 = neoflash_script::compile_with_program(&as2_frame, &program)
        .expect("Flash MX AS2 frame script compiles");
    assert!(compiled_as2.contains("__nfLegacySuperConstruct"));
    assert!(compiled_as2.contains("__nfLegacySuperMethod"));
    assert!(compiled_as2.contains("NetServices"));

    let as1_frame = neoflash_core::Script {
        language: ScriptLanguage::ActionScript1,
        source: "var re = new RegExp(\"a+\", \"g\");\n\
                 with (this) {\n\
                     btn.onRelease = function() {\n\
                         var target = eval(\"clip0\");\n\
                     };\n\
                 }\n"
        .into(),
    };
    let compiled_as1 = neoflash_script::compile_with_program(&as1_frame, &program)
        .expect("Flash MX AS1 script with RegExp and with-closure compiles");
    assert!(compiled_as1.contains("RegExp"));
}

#[test]
fn actionscript_compiler_and_runtime_audit_fixes_rt23_rt25_rt27_rt28_rt29_rt31_rt32_rt39_rt40_rt44_rt45_rt47_rt48()
 {
    use neoflash_core::Script;
    use std::io::Write;
    use std::process::{Command, Stdio};

    // 1. RT-23: `ifFrameLoaded` does not trigger false `unreachable-code` warnings.
    let if_frame_src = "function checkLoad() {\n    ifFrameLoaded(999) {\n        return 1;\n    }\n    ifFrameLoaded(\"Scene 2\", 10) {\n        return 2;\n    }\n    return 42;\n}\n";
    let warnings = neoflash_script::check_warnings(&Script {
        language: ScriptLanguage::ActionScript2,
        source: if_frame_src.into(),
    });
    assert!(
        !warnings.iter().any(|w| w.code == "unreachable-code"),
        "ifFrameLoaded body is conditional; unexpected warnings: {warnings:?}"
    );
    let dead_warnings = neoflash_script::check_warnings(&Script {
        language: ScriptLanguage::ActionScript2,
        source: "function f() { return 1; return 2; }".into(),
    });
    assert!(dead_warnings.iter().any(|w| w.code == "unreachable-code"));

    // 2. RT-32: Non-constant optional parameter defaults inside E4X selectors are rejected.
    for bad_e4x_default in [
        "var holder:Object = { s: 1 }; var x:XML = <a/>; var v:* = x.@[ (function(a:int = holder.s):String { return 'id'; })() ];",
        "var holder:Object = { s: 1 }; var x:XML = <a/>; var v:* = x.(function(a:int = holder.s):Namespace { return null; })()::item;",
        "var holder:Object = { s: 1 }; var x:XML = <a/>; with (x) { var v:* = @[(function(a:int = holder.s):String { return 'id'; })()]; }",
    ] {
        let res = neoflash_script::compile(&Script {
            language: ScriptLanguage::ActionScript3,
            source: bad_e4x_default.into(),
        });
        assert!(
            res.is_err(),
            "expected non-constant parameter default in E4X selector to be rejected: {bad_e4x_default}"
        );
    }

    // 3. RT-40: AS2 `catch` parameter in one function does not poison unrelated functions in the same script.
    let as2_catch_ok = Script {
        language: ScriptLanguage::ActionScript2,
        source: "function readTimelineErr() { return err; }\nfunction handleOther() { try { throw 'x'; } catch (err) { trace(err); } }\n".into(),
    };
    assert!(
        neoflash_script::compile(&as2_catch_ok).is_ok(),
        "unrelated function must not be blocked by sibling function's catch parameter"
    );
    let as2_catch_leak = Script {
        language: ScriptLanguage::ActionScript2,
        source: "function leaky() { try { throw 'x'; } catch (err) {} return err; }\n".into(),
    };
    assert!(
        neoflash_script::compile(&as2_catch_leak).is_err(),
        "reading catch parameter outside catch in same function must still fail"
    );

    // 4. RT-48: Invalid AS3 constructor `super()` placements are diagnosed cleanly.
    for invalid_sub in [
        "package { public class Sub extends Base { public function Sub() { while (false) { super(); } } } }",
        "package { public class Sub extends Base { public function Sub() { try { super(); } catch (e:*) {} } } }",
        "package { public class Sub extends Base { public function Sub() { super(); super(); } } }",
        "package { public class Sub extends Base { public function Sub(flag:Boolean) { if (flag) { return; } super(); } } }",
        "package { public class Sub extends Base { public function Sub(flag:Boolean) { if (flag) { super(); } } } }",
        "package { public class Sub extends Base { public function Sub() { var f:Function = function():void { super(); }; } } }",
    ] {
        let p = project(&[
            (
                "Base.as",
                "package { public class Base { public function Base() {} } }",
            ),
            ("Sub.as", invalid_sub),
        ]);
        let errs = neoflash_script::compile_project(&p).expect_err(&format!(
            "must reject invalid super() placement: {invalid_sub}"
        ));
        assert!(!errs.is_empty());
    }

    // 5. Compile a comprehensive AS3 project covering RT-44 (tab/comment includes),
    //    RT-45 (escaped namespace URIs), RT-47 (alphabetical-independent lazy static init),
    //    RT-48 (nested block & if/else `super()` instance field init), RT-28, and RT-29.
    let mut rt_proj = project(&[
        (
            "ns/EscNs.as",
            "package ns { public namespace escNs = \"urn:neo\\u002Fns\\x3A1\"; }",
        ),
        (
            "ns/LitNs.as",
            "package ns { public namespace litNs = \"urn:neo/ns:1\"; }",
        ),
        (
            "pkg/Alpha.as",
            "package pkg {\n\
             public class Alpha {\n\
                 public static const COMPUTED:int = Zeta.SEED + 5;\n\
                 public static var orderLog:String = Zeta.record('Alpha');\n\
             }\n\
             }",
        ),
        (
            "pkg/Zeta.as",
            "package pkg {\n\
             public class Zeta {\n\
                 public static var log:Array = [];\n\
                 public static var SEED:int = initSeed();\n\
                 private static function initSeed():int { log.push('ZetaInit'); return 42; }\n\
                 public static function record(tag:String):String { log.push(tag); return log.join(','); }\n\
             }\n\
             }",
        ),
        (
            "pkg/IFeature.as",
            "package pkg { public interface IFeature { function label():String; } }",
        ),
        (
            "pkg/BaseBox.as",
            "package pkg {\n\
             public class BaseBox {\n\
                 public var seed:int;\n\
                 public function BaseBox(s:int) { this.seed = s; }\n\
             }\n\
             }",
        ),
        (
            "pkg/SubBox.as",
            "package pkg {\n\
             import ns.escNs;\n\
             import ns.litNs;\n\
             public class SubBox extends BaseBox implements IFeature {\n\
                 /*lead*/include\t\"../inc/extra.as\";\n\
                 public var readyTag:String = 'tag:' + this.seed;\n\
                 public var observedInCtor:String;\n\
                 escNs var secret:String = 'ns-ok';\n\
                 public function SubBox(branch:Boolean) {\n\
                     if (branch) {\n\
                         { super(10); this.observedInCtor = this.readyTag + ':' + INCLUDED_BONUS; }\n\
                     } else {\n\
                         super(20);\n\
                         this.observedInCtor = this.readyTag + ':alt';\n\
                     }\n\
                 }\n\
                 public function label():String { use namespace litNs; return secret + ':' + this.observedInCtor; }\n\
             }\n\
             }",
        ),
        (
            "pkg/FailClip.as",
            "package pkg {\n\
             import flash.display.Sprite;\n\
             public class FailClip extends Sprite {\n\
                 public function FailClip(shouldThrow:Boolean) {\n\
                     super();\n\
                     if (shouldThrow) { throw new Error('ctor-boom'); }\n\
                 }\n\
             }\n\
             }",
        ),
        (
            "pkg/Unrelated.as",
            "package pkg { public class Unrelated { public var x:int = 1; } }",
        ),
    ]);
    rt_proj.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "inc-extra",
            "inc/extra.as",
            "text/plain",
            b"private static const INCLUDED_BONUS:int = 7;\n",
        )
        .unwrap(),
    );
    rt_proj.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "inc-frame",
            "inc/frame_inc.as",
            "text/plain",
            b"var fromFrameInclude:int = 99;\n",
        )
        .unwrap(),
    );

    let compiled_prog =
        neoflash_script::compile_project(&rt_proj).expect("RT audit AS3 project compiles");

    let frame_script = Script {
        language: ScriptLanguage::ActionScript3,
        source: r#"import pkg.Alpha;
import pkg.Zeta;
import pkg.SubBox;
import pkg.FailClip;
import flash.utils.getQualifiedClassName;
import flash.utils.getQualifiedSuperclassName;
import flash.utils.getDefinitionByName;
import flash.utils.describeType;
include/*inline*/"inc/frame_inc.as";

var b1:SubBox = new SubBox(true);
var b2:SubBox = new SubBox(false);

var e4xLog:Array = [];
function pickAttr():String { e4xLog.push("attr"); return "id"; }
function pickNs():String { e4xLog.push("ns"); return ""; }
function pickKey():String { e4xLog.push("key"); return "child"; }
var xmlObj:XML = <root id="r1"><child>v</child></root>;
var rAttr:String = String(xmlObj.@[pickAttr()]);
xmlObj.@[pickAttr()] = "r2";
xmlObj.@[pickAttr()] += "!";
var rChild:String = String(xmlObj.(pickNs())::[pickKey()]);
var rWith:String = "";
with (xmlObj) { rWith = String(@[pickAttr()]); }

this.summary = {
    frameInc: fromFrameInclude,
    alphaComputed: Alpha.COMPUTED,
    zetaLog: Zeta.log.join(","),
    b1: b1.label(),
    b2: b2.label(),
    e4xCalls: e4xLog.join(","),
    e4xVals: [rAttr, String(xmlObj.@id), rChild, rWith].join("|"),
    qNull: getQualifiedClassName(null),
    qPrim: getQualifiedClassName(123),
    qPlain: getQualifiedClassName({}),
    qSub: getQualifiedClassName(b1),
    qSuper: getQualifiedSuperclassName(b1),
    qDefOk: getDefinitionByName("pkg.SubBox") === SubBox,
    qDesc: String(describeType(b1))
};
"#
        .into(),
    };
    let compiled_frame = neoflash_script::compile_with_program(&frame_script, &compiled_prog)
        .expect("RT audit AS3 frame script compiles");

    let js_harness = format!(
        r#"
const discarded = [];
const allocated = [];
function MockSprite() {{}}
MockSprite.__nfAllocate = () => {{
    const inst = Object.create(MockSprite.prototype);
    allocated.push(inst);
    return inst;
}};
MockSprite.__nfInitialize = () => {{}};
MockSprite.__nfIs = (v) => v instanceof MockSprite;
MockSprite.__nfDiscardProvisional = (inst) => {{ discarded.push(inst); }};

const reflectBatchSizes = [];
function makeXmlMock() {{
    const attrs = {{ id: "r1" }};
    const children = {{ child: "v" }};
    const makeList = (getter, setter) => ({{
        __nfIsXml: true,
        toString() {{ return String(getter()); }},
        valueOf() {{ return getter(); }},
        __nfAssign(val) {{ setter(String(val)); return val; }},
    }});
    const xmlNode = {{
        __nfIsXml: true,
        __nfSelect(sel) {{
            if (sel.attribute) {{
                const k = String(sel.local);
                return makeList(() => attrs[k] ?? "", (v) => {{ attrs[k] = v; }});
            }}
            const k = String(sel.local);
            return makeList(() => children[k] ?? "", (v) => {{ children[k] = v; }});
        }},
        __nfSetSelect(sel, val) {{
            const s = String(val);
            if (sel.attribute) attrs[String(sel.local)] = s;
            else children[String(sel.local)] = s;
            return s;
        }}
    }};
    const XMLCtor = function(v) {{
        if (typeof v === "string" && v.startsWith("<type")) {{
            return {{ __nfIsXml: true, toString() {{ return v; }}, valueOf() {{ return v; }} }};
        }}
        return xmlNode;
    }};
    XMLCtor.__nfIs = (v) => Boolean(v && v.__nfIsXml);
    const XMLListCtor = function(v) {{ return v; }};
    XMLListCtor.__nfIs = (v) => Boolean(v && v.__nfIsXml);
    return {{
        is: (v) => Boolean(v && v.__nfIsXml),
        kind: (v) => (v && v.__nfIsXml ? "xml" : null),
        literal: () => xmlNode,
        namespace: (prefix, uri) => ({{ prefix, uri, toString() {{ return this.uri; }}, valueOf() {{ return this.uri; }} }}),
        XML: XMLCtor,
        XMLList: XMLListCtor,
        Namespace: function(prefix, uri) {{
            if (arguments.length === 1) {{ this.uri = String(prefix ?? ""); }}
            else {{ this.prefix = prefix; this.uri = String(uri ?? ""); }}
        }},
        QName: function(ns, local) {{ this.uri = ns ? String(ns.uri ?? ns) : ""; this.localName = String(local ?? ""); }},
        selector: (local, ns, attribute, descendant) => ({{ local, ns, attribute: Boolean(attribute), descendant: Boolean(descendant) }}),
        ref: (receiver, sel) => ({{
            get: () => receiver.__nfSelect(sel),
            set: (val) => receiver.__nfSetSelect(sel, val),
            delete: () => true,
        }}),
    }};
}}

const __nfBuiltins = {{
    __nfTrace: () => {{}},
    __nfLegacy: {{
        math: {{ as3: Math, as2: Math }},
        date: {{ as3: Date, as2: Date }},
        objects3: {{ arrays: {{ classes: new Map(), methods: new WeakMap() }} }},
    }},
    "flash.display.Sprite": MockSprite,
    __nfXML: makeXmlMock(),
    __nfObjectExecute(req) {{
        if (req.op === "defaultString") return "[object Object]";
        if (Array.isArray(req.classes)) {{
            reflectBatchSizes.push({{ op: req.op, kind: req.value?.kind || null, count: req.classes.length, names: req.classes.map(c => c.name) }});
        }}
        if (req.op === "getQualifiedClassName") {{
            if (req.value?.kind === "null") return "null";
            if (req.value?.kind === "int" || req.value?.kind === "number") return "int";
            if (req.value?.kind === "object" || req.value?.kind === "native") return "Object";
            if (req.value?.kind === "project") return req.value.name;
        }}
        if (req.op === "getQualifiedSuperclassName") return "pkg::BaseBox";
        if (req.op === "getDefinitionByName") return req.name;
        if (req.op === "describeType") return "<type name=\"" + (req.value?.name || "") + "\"/>";
        return null;
    }}
}};

// Load intrinsics prelude directly so RT-25, RT-27, RT-31 helpers are also tested directly!
const preludeFn = new Function("__nfBuiltins", "const __nfNumber=Number,__nfString=String,__nfBoolean=Boolean,__nfTypeError=TypeError,__nfAs2Method=__nfBuiltins.__nfAs2Method,__nfAs2Value=__nfBuiltins.__nfAs2Value,__nfDisplay=__nfBuiltins.__nfDisplay,__nfLegacy=__nfBuiltins.__nfLegacy,__nfXML=__nfBuiltins.__nfXML;\n" + {prelude_json} + "\nreturn {{ __nfArrayExecute, __nfQualifiedMethod, __nfToStringValue }};");
const helpers = preludeFn(__nfBuiltins);

// RT-25: 1,000,000-element sparse array in-place splice succeeds; overflow throws; borrowed join reads length once.
const million = [];
million.length = 1000000;
million[0] = "old";
const removed = helpers.__nfArrayExecute(million, "splice", [0, 1, "new"], true, null);
let overflowThrew = false;
try {{
    helpers.__nfArrayExecute(million, "splice", [0, 0, "extra"], true, null);
}} catch (e) {{
    overflowThrew = e instanceof RangeError;
}}
let joinLenReads = 0;
const arrayLike = {{
    get length() {{ joinLenReads++; return 2; }},
    0: "left",
    1: "right"
}};
const joinedOnce = helpers.__nfArrayExecute(arrayLike, "join", ["-"], true, null);
let localeLenReads = 0;
const localeLike = {{
    get length() {{ localeLenReads++; return 2; }},
    0: "x",
    1: "y"
}};
const localeJoined = helpers.__nfArrayExecute(localeLike, "toLocaleString", [], true, null);

// RT-27: __nfQualifiedMethod captures symbol method once before evaluating arguments.
const nsSym = Symbol.for("neoflash.ns.urn:test::act");
let symGetterReads = 0;
let activeImpl = function(v) {{ return "first:" + v; }};
const nsObj = {{}};
Object.defineProperty(nsObj, nsSym, {{
    configurable: true,
    get() {{ symGetterReads++; return activeImpl; }},
    set(fn) {{ activeImpl = fn; }}
}});
const boundQual = helpers.__nfQualifiedMethod(nsObj, "urn:test", "act");
const qualResult = boundQual((nsObj[nsSym] = function(v) {{ return "replaced:" + v; }}, "arg"));

// RT-31: __nfToStringValue reads `.toString` getter once and falls back to `.valueOf`.
let toStringReads = 0;
const onceStringable = {{
    get toString() {{
        toStringReads++;
        const n = toStringReads;
        return function() {{ return "label-" + n; }};
    }}
}};
const strOnce = helpers.__nfToStringValue(onceStringable, true, {{ defaultObjectMethod: Object.prototype.toString }});
const valueOfFallback = helpers.__nfToStringValue({{ toString: null, valueOf() {{ return "from-valueOf"; }} }}, true, null);

// Instantiate ProjectProgram and test RT-28, RT-29, RT-39, RT-44, RT-45, RT-47, RT-48.
const programFn = new Function("__nfBuiltins", {prog_code_json});
const prog = programFn(__nfBuiltins);

const okClip = prog.construct("pkg.FailClip", [false]);
let failThrew = false;
try {{
    prog.construct("pkg.FailClip", [true]);
}} catch (e) {{
    failThrew = String(e.message).includes("ctor-boom");
}}

const frameThis = {{}};
const frameFn = new Function("__nfBuiltins", "__nfProgram", "trace", "__nfXML", {frame_code_json});
frameFn.call(frameThis, __nfBuiltins, prog, () => {{}}, __nfBuiltins.__nfXML);

console.log(JSON.stringify({{
    spliceReplaced: [removed[0], million[0], million.length, overflowThrew],
    joinOnce: [joinedOnce, joinLenReads, localeJoined, localeLenReads],
    qualOnce: [qualResult, symGetterReads],
    strOnce: [strOnce, toStringReads, valueOfFallback],
    discardedCount: discarded.length,
    allocatedCount: allocated.length,
    failThrew,
    okClipKept: !discarded.includes(okClip),
    reflectBatchSizes,
    summary: frameThis.summary
}}));
"#,
        prelude_json = serde_json::to_string(&neoflash_script::as_runtime_prelude_js()).unwrap(),
        prog_code_json = serde_json::to_string(&compiled_prog.code).unwrap(),
        frame_code_json = serde_json::to_string(&compiled_frame).unwrap(),
    );

    let mut child = Command::new("node")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn node");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(js_harness.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "Node harness failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let res: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("parse Node JSON output");

    // RT-25 assertions
    assert_eq!(
        res["spliceReplaced"],
        serde_json::json!(["old", "new", 1_000_000, true])
    );
    assert_eq!(
        res["joinOnce"],
        serde_json::json!(["left-right", 1, "x,y", 1])
    );

    // RT-27 assertions
    assert_eq!(res["qualOnce"], serde_json::json!(["first:arg", 1]));

    // RT-31 assertions
    assert_eq!(
        res["strOnce"],
        serde_json::json!(["label-1", 1, "from-valueOf"])
    );

    // RT-28 assertions
    assert_eq!(res["failThrew"], true);
    assert_eq!(res["allocatedCount"], 2);
    assert_eq!(res["discardedCount"], 1);
    assert_eq!(res["okClipKept"], true);

    // RT-29 assertions: filtered `request.classes`
    let batches = res["reflectBatchSizes"].as_array().unwrap();
    assert_eq!(batches[0]["count"], 0, "null sends 0 classes: {batches:?}");
    assert_eq!(
        batches[1]["count"], 0,
        "primitive sends 0 classes: {batches:?}"
    );
    assert_eq!(
        batches[2]["count"], 0,
        "plain object sends 0 classes: {batches:?}"
    );
    assert_eq!(
        batches[3]["count"], 1,
        "getQualifiedClassName(inst) sends 1 class: {batches:?}"
    );
    let super_names = batches[4]["names"].as_array().unwrap();
    assert!(
        !super_names
            .iter()
            .any(|n| n == "pkg.Unrelated" || n == "pkg.Alpha"),
        "getQualifiedSuperclassName must omit unrelated classes: {super_names:?}"
    );
    assert_eq!(
        batches[5]["count"], 1,
        "getDefinitionByName sends 1 class: {batches:?}"
    );
    let desc_names = batches[6]["names"].as_array().unwrap();
    assert!(
        desc_names.iter().any(|n| n == "pkg.SubBox")
            && desc_names.iter().any(|n| n == "pkg.BaseBox")
            && desc_names.iter().any(|n| n == "pkg.IFeature")
            && !desc_names.iter().any(|n| n == "pkg.Unrelated"),
        "describeType sends closure without unrelated classes: {desc_names:?}"
    );

    // RT-39, RT-44, RT-45, RT-47, RT-48 assertions
    let sum = &res["summary"];
    assert_eq!(sum["frameInc"], 99);
    assert_eq!(sum["alphaComputed"], 47);
    assert_eq!(sum["zetaLog"], "ZetaInit,Alpha");
    assert_eq!(sum["b1"], "ns-ok:tag:10:7");
    assert_eq!(sum["b2"], "ns-ok:tag:20:alt");
    assert_eq!(
        sum["e4xCalls"], "attr,attr,attr,ns,key,attr",
        "each E4X selector expression must evaluate exactly once in order"
    );
    assert_eq!(sum["e4xVals"], "r1|r2!|v|r2!");
    assert_eq!(sum["qDefOk"], true);
}
