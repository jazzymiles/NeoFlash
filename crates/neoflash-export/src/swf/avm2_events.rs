//! Compile NeoFlash object scripts into native AVM2 listeners. The parent
//! timeline knows which placements have actions, even when they share one
//! dictionary character. Each placement gets its own activation and receiver.

use super::*;

pub(super) fn scripted(element: &Element) -> bool {
    element
        .scripts
        .iter()
        .any(|os| os.script.language == ScriptLanguage::ActionScript3)
}

fn placements(timeline: &Timeline) -> impl Iterator<Item = (&Element, u32, u32)> {
    timeline
        .layers
        .iter()
        .filter(|layer| {
            layer.visible && !matches!(layer.properties.role, LayerRole::Guide | LayerRole::Folder)
        })
        .flat_map(|layer| {
            let end = layer
                .properties
                .end_frame
                .unwrap_or(timeline.frame_count)
                .min(timeline.frame_count);
            layer
                .keyframes
                .iter()
                .enumerate()
                .filter(move |(_, key)| key.frame < end)
                .flat_map(move |(idx, key)| {
                    let stop = layer
                        .keyframes
                        .get(idx + 1)
                        .map_or(end, |k| k.frame.min(end));
                    key.elements
                        .iter()
                        .map(move |element| (element, key.frame, stop))
                })
        })
}

pub(super) fn has_events(timeline: &Timeline) -> bool {
    placements(timeline).any(|(el, _, _)| scripted(el))
}

/// Keep the authored instance name. Allocate synthetic names deterministically
/// per timeline only for unnamed scripted objects, without shadowing siblings.
pub(super) fn anonymous_names(timeline: &Timeline) -> HashMap<String, String> {
    let names: HashSet<_> = placements(timeline)
        .map(|(el, _, _)| el.name.as_str())
        .collect();
    let mut result = HashMap::new();
    let mut suffix = 0;
    for (el, _, _) in placements(timeline) {
        if scripted(el) && el.name.is_empty() {
            result.entry(el.id.clone()).or_insert_with(|| {
                loop {
                    suffix += 1;
                    let candidate = format!("__nfObject{suffix}");
                    if !names.contains(candidate.as_str()) {
                        break candidate;
                    }
                }
            });
        }
    }
    result
}

/// Flash can retain an instance on a backwards seek when both its character
/// and depth match. Give unrelated scripted placements separate depths while
/// preserving the order of the original slots, mask ranges and tween identity.
#[derive(Default)]
pub(super) struct EventDepths {
    shifts: Vec<u16>,
    offsets: HashMap<(u16, usize), u16>,
}

impl EventDepths {
    pub(super) fn new(
        timeline: &Timeline,
        layout: &SwfTimelineLayout,
    ) -> Result<Self, SwfLayoutIssue> {
        let max_depth = layout
            .depth_bands
            .iter()
            .map(|&(_, end)| end)
            .max()
            .unwrap_or(0);
        let mut shifts = vec![0; usize::from(max_depth) + 2];
        let mut offsets = HashMap::new();
        let mut ordinary = HashSet::new();
        let mut last_rank = HashMap::<u16, u16>::new();
        for (layer, &(base, _)) in timeline.layers.iter().zip(&layout.depth_bands) {
            if base == 0 {
                continue;
            }
            let end = layer
                .properties
                .end_frame
                .unwrap_or(timeline.frame_count)
                .min(timeline.frame_count);
            for (idx, key) in layer
                .keyframes
                .iter()
                .enumerate()
                .take_while(|(_, k)| k.frame < end)
            {
                for (offset, element) in key.elements.iter().enumerate() {
                    let depth = base
                        .checked_add(
                            u16::try_from(offset).map_err(|_| SwfLayoutIssue::DepthOverflow)?,
                        )
                        .ok_or(SwfLayoutIssue::DepthOverflow)?;
                    if !scripted(element) {
                        ordinary.insert(depth);
                        continue;
                    }
                    let continued = idx
                        .checked_sub(1)
                        .and_then(|i| layer.keyframes[i].elements.get(offset))
                        .is_some_and(|prev| {
                            prev.id == element.id
                                && prev.name == element.name
                                && prev.scripts == element.scripts
                        });
                    let rank = last_rank.entry(depth).or_default();
                    if !continued {
                        *rank = rank.checked_add(1).ok_or(SwfLayoutIssue::DepthOverflow)?;
                    }
                    offsets.insert((depth, idx), *rank - 1);
                }
            }
        }
        for (&(depth, _), offset) in &mut offsets {
            if ordinary.contains(&depth) {
                *offset = offset.checked_add(1).ok_or(SwfLayoutIssue::DepthOverflow)?;
            }
        }
        for (depth, count) in last_rank {
            shifts[usize::from(depth) + 1] = if ordinary.contains(&depth) {
                count
            } else {
                count - 1
            };
        }
        let mut extra = 0u16;
        for shift in &mut shifts {
            extra = extra
                .checked_add(*shift)
                .ok_or(SwfLayoutIssue::DepthOverflow)?;
            *shift = extra;
        }
        max_depth
            .checked_add(extra)
            .ok_or(SwfLayoutIssue::DepthOverflow)?;
        Ok(Self { shifts, offsets })
    }

    pub(super) fn placement(&self, depth: u16, key: Option<usize>) -> u16 {
        let shift = self.shifts.get(usize::from(depth)).copied().unwrap_or(0);
        let offset = key
            .and_then(|k| self.offsets.get(&(depth, k)))
            .copied()
            .unwrap_or(0);
        depth + shift + offset
    }

    pub(super) fn clip_end(&self, end: u16) -> u16 {
        end + self.shifts.get(usize::from(end) + 1).copied().unwrap_or(0)
    }
}

pub(super) fn check_layout(
    timeline: &Timeline,
    options: &SwfPublishOptions,
) -> Result<(), SwfLayoutIssue> {
    let layout = compute_swf_timeline_layout(timeline)?;
    if options.profile.is_avm2() && !options.scriptless_mode && has_events(timeline) {
        EventDepths::new(timeline, &layout)?;
    }
    Ok(())
}

impl SwfDictionaryCompiler<'_> {
    /// An AVM2 Shape (including bitmap quads) cannot be a mouse target.
    /// Keep the art at local identity inside a mouse-receiving MovieClip.
    pub(super) fn interactive_art(&mut self, cid: u16) -> u16 {
        let mut place = SwfBitWriter::new();
        place.u8(0x06); // HasCharacter | HasMatrix
        place.u16(1);
        place.u16(cid);
        place.u8(0); // identity
        let mut tags = SwfBitWriter::new();
        tags.write_tag(26, &place.buf);
        tags.write_tag(1, &[]);
        tags.write_tag(0, &[]);
        let key = (1, crate::sha256_bytes(&tags.buf));
        if let Some(&existing) = self.anonymous_sprites.get(&key) {
            return existing;
        }
        let sid = self.alloc_char_id();
        self.anonymous_sprites.insert(key, sid);
        let mut sprite = SwfBitWriter::new();
        sprite.u16(sid);
        sprite.u16(1);
        sprite.bytes(&tags.buf);
        self.root_tags.write_tag(39, &sprite.buf);
        sid
    }
}

fn private_method(cls: &mut AbcClassSpec, name: String, params: Vec<String>, body: Vec<SwfStmt>) {
    cls.method_meta.insert(
        name.clone(),
        AbcMethodMeta {
            is_private: true,
            param_types: vec![None; params.len()],
            ..Default::default()
        },
    );
    cls.extra_methods.push((name, params, body));
}

/// Build only the fixed glue with the existing parser. The authored body is
/// parsed separately, so comments, strings and return statements never alter
/// the enclosing listener, and import directives apply to the generated ABC.
fn installer(
    project: &Project,
    cls: &mut AbcClassSpec,
    el: &Element,
) -> Result<(String, Vec<SwfStmt>), String> {
    let mut scripts = Vec::new();
    for os in el
        .scripts
        .iter()
        .filter(|os| os.script.language == ScriptLanguage::ActionScript3)
    {
        let source = expand_swf_includes(project, os.script.language, "", &os.script.source)?;
        extract_script_imports(
            &source,
            &mut cls.imported_classes,
            &mut cls.wildcard_packages,
        );
        scripts.push((os.event, source));
    }
    let mut prefix = "__nf".to_string();
    while scripts.iter().any(|(_, source)| source.contains(&prefix)) {
        prefix.push('_');
    }
    let target = format!("{prefix}Target");
    let mut statements = Vec::new();
    let mut on_mount = String::new();
    let mut on_unmount = String::new();
    let mut on_load = String::new();
    let mut on_remove = String::new();
    let mut declared = HashSet::new();
    for (idx, (event, source)) in scripts.into_iter().enumerate() {
        let handler = format!("{prefix}Handler{idx}");
        let mut body = Vec::new();
        for stmt in parse_swf_statements_strict(&source, true)? {
            // Uninitialised script-level variables like a click counter belong
            // to this placement, not to the dictionary character or the call.
            if let SwfStmt::VarDecl {
                name, init: None, ..
            } = &stmt
            {
                if declared.insert(name.clone()) {
                    statements.push(stmt);
                }
            } else {
                body.push(stmt);
            }
        }
        statements.push(SwfStmt::VarDecl {
            name: handler.clone(),
            type_ann: None,
            init: Some(SwfExpr::Function {
                name: None,
                params: vec!["event".to_owned()],
                param_types: vec![None],
                return_type: None,
                opt_defaults: Vec::new(),
                rest_param: None,
                body,
            }),
        });
        let listener = format!("{prefix}Listener{idx}");
        let callback =
            format!("var {listener} = function(e) {{ {handler}.call(e.currentTarget, e); }};");
        match event {
            ObjectEvent::Load => on_load.push_str(&format!("{handler}.call({target}, e);")),
            ObjectEvent::Click => {
                statements.extend(parse_swf_statements_strict(
                    &format!(r#"{callback} {target}.addEventListener("click", {listener});"#),
                    true,
                )?);
                on_remove.push_str(&format!(
                    r#"{target}.removeEventListener("click", {listener});"#
                ));
            }
            ObjectEvent::EnterFrame => {
                statements.extend(parse_swf_statements_strict(&callback, true)?);
                on_mount.push_str(&format!(
                    r#"{target}.addEventListener("enterFrame", {listener});"#
                ));
                on_unmount.push_str(&format!(
                    r#"{target}.removeEventListener("enterFrame", {listener});"#
                ));
            }
        }
    }
    // enterFrame is broadcast even to detached display objects. Remove it
    // while off stage, and run Load only once in the life of this instance.
    if !on_load.is_empty() || !on_mount.is_empty() {
        if !on_load.is_empty() {
            on_mount.push_str(&format!(
                "if (!{prefix}Loaded) {{ {prefix}Loaded = true; {on_load} }}"
            ));
        }
        if !on_unmount.is_empty() {
            statements.extend(parse_swf_statements_strict(
                &format!(
                    r#"
                var {prefix}Unmount = function(e) {{ {on_unmount} }};
                {target}.addEventListener("removedFromStage", {prefix}Unmount);
            "#
                ),
                true,
            )?);
            on_remove.push_str(&format!(
                r#"{on_unmount} {target}.removeEventListener("removedFromStage", {prefix}Unmount);"#
            ));
        }
        statements.extend(parse_swf_statements_strict(
            &format!(
                r#"
            var {prefix}Loaded = false;
            var {prefix}Mount = function(e) {{ {on_mount} }};
            {target}.addEventListener("addedToStage", {prefix}Mount);
        "#
            ),
            true,
        )?);
        on_remove.push_str(&format!(
            r#"{target}.removeEventListener("addedToStage", {prefix}Mount);"#
        ));
    }
    statements.extend(parse_swf_statements_strict(
        &format!(
            r#"
        var {prefix}Remove = function(e) {{
            if (e.target === {target}) {{
                {target}.removeEventListener("removed", {prefix}Remove);
                {on_remove}
            }}
        }};
        {target}.addEventListener("removed", {prefix}Remove);
    "#
        ),
        true,
    )?);
    if !on_mount.is_empty() {
        statements.extend(parse_swf_statements_strict(&format!(r#"
            if ({target}.stage != null) {{ {prefix}Mount({{type:"addedToStage", target:{target}, currentTarget:{target}}}); }}
        "#),true)?);
    }
    Ok((target, statements))
}

pub(super) fn install(
    project: &Project,
    cls: &mut AbcClassSpec,
    timeline: &Timeline,
) -> Result<SwfStmt, String> {
    let generated = anonymous_names(timeline);
    let mut prefix = "__nfEvents".to_string();
    while cls
        .extra_methods
        .iter()
        .any(|(name, _, _)| name.starts_with(&prefix))
        || cls
            .instance_fields
            .iter()
            .any(|(name, _, _)| name.starts_with(&prefix))
        || placements(timeline).any(|(el, _, _)| el.name.starts_with(&prefix))
    {
        prefix.push('_');
    }
    let mut dispatch = Vec::new();
    for (idx, (el, start, end)) in placements(timeline)
        .filter(|(el, _, _)| scripted(el))
        .enumerate()
    {
        let name = generated
            .get(&el.id)
            .filter(|_| el.name.is_empty())
            .unwrap_or(&el.name);
        let method = format!("{prefix}Install{idx}");
        let (target, body) = installer(project, cls, el)?;
        private_method(cls, method.clone(), vec![target], body);
        let mut body =
            parse_swf_statements_strict(&format!("this.{method}(child); return;"), true)?;
        if start > 0 || end < timeline.frame_count {
            body = vec![SwfStmt::If {
                cond: SwfExpr::Binary {
                    op: SwfBinaryOp::And,
                    lhs: Box::new(frame_comparison(SwfBinaryOp::Gt, start)),
                    rhs: Box::new(frame_comparison(SwfBinaryOp::Le, end)),
                },
                then_branch: body,
                else_branch: None,
            }];
        }
        dispatch.push(SwfStmt::If {
            cond: SwfExpr::Binary {
                op: SwfBinaryOp::StrictEq,
                lhs: Box::new(SwfExpr::Member(
                    Box::new(SwfExpr::Ident("child".into())),
                    "name".into(),
                )),
                rhs: Box::new(SwfExpr::Str(name.clone())),
            },
            then_branch: body,
            else_branch: None,
        });
    }
    private_method(cls, format!("{prefix}Bind"), vec!["child".into()], dispatch);
    // Initial children can be placed during super(). "added" then covers
    // forward play, goto, and newly constructed instances on re-entry. Keep
    // the duplicate guard limited to the currently attached children.
    let setup = parse_swf_statements_strict(
        &format!(
            r#"
        var owner = this;
        var seen = new flash.utils.Dictionary();
        var bind = function(child) {{
            if (child.parent === owner && !seen[child]) {{
                seen[child] = true;
                owner.{prefix}Bind(child);
            }}
        }};
        this.addEventListener("added", function(e) {{ bind(e.target); }});
        this.addEventListener("removed", function(e) {{ delete seen[e.target]; }});
        for (var i = 0; i < this.numChildren; i++) {{ bind(this.getChildAt(i)); }}
    "#
        ),
        true,
    )?;
    private_method(cls, format!("{prefix}Setup"), vec![], setup);
    Ok(SwfStmt::Expr(SwfExpr::Call {
        callee: Box::new(SwfExpr::Member(
            Box::new(SwfExpr::Ident("this".into())),
            format!("{prefix}Setup"),
        )),
        args: vec![],
    }))
}

fn frame_comparison(op: SwfBinaryOp, zero_based: u32) -> SwfExpr {
    SwfExpr::Binary {
        op,
        lhs: Box::new(SwfExpr::Member(
            Box::new(SwfExpr::Ident("this".into())),
            "currentFrame".into(),
        )),
        rhs: Box::new(SwfExpr::Int(zero_based as i32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::{Keyframe, Script};

    fn scripted_art(id: &str, name: &str, source: &str) -> Element {
        Element {
            id: id.into(),
            name: name.into(),
            kind: ElementKind::Rectangle {
                width: 100.0,
                height: 50.0,
                fill: [255; 4],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            scripts: vec![ObjectScript {
                event: ObjectEvent::Click,
                script: Script {
                    language: ScriptLanguage::ActionScript3,
                    source: source.into(),
                },
            }],
            ..Element::default()
        }
    }

    fn options() -> SwfPublishOptions {
        SwfPublishOptions {
            compression: SwfCompression::UncompressedFws,
            ..Default::default()
        }
    }

    fn contains(bytes: &[u8], text: &str) -> bool {
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    }

    #[test]
    fn object_only_owner_generates_native_listeners_and_distinct_seek_depths() {
        let mut project = Project::blank();
        let timeline = &mut project.symbols[0].timeline;
        timeline.frame_count = 3;
        let mut first = scripted_art(
            "a",
            "",
            r#"var hits:int; hits++; trace("anonymous-click",hits);"#,
        );
        for (event, source) in [
            (ObjectEvent::Load, "this.ticks = 0;"),
            (ObjectEvent::EnterFrame, "this.ticks++;"),
        ] {
            first.scripts.push(ObjectScript {
                event,
                script: Script {
                    language: ScriptLanguage::ActionScript3,
                    source: source.into(),
                },
            });
        }
        let second = scripted_art("b", "__nfObject1", r#"trace("named-click",this.name);"#);
        timeline.layers[0].keyframes = vec![
            Keyframe {
                frame: 0,
                elements: vec![first.clone()],
                ..Default::default()
            },
            Keyframe {
                frame: 1,
                elements: vec![first],
                ..Default::default()
            },
            Keyframe {
                frame: 2,
                elements: vec![second],
                ..Default::default()
            },
        ];
        let layout = compute_swf_timeline_layout(timeline).unwrap();
        let depths = EventDepths::new(timeline, &layout).unwrap();
        assert_eq!(depths.placement(1, Some(0)), depths.placement(1, Some(1)));
        assert_ne!(depths.placement(1, Some(1)), depths.placement(1, Some(2)));
        assert_eq!(depths.clip_end(1), depths.placement(1, Some(2)));
        assert_eq!(anonymous_names(timeline)["a"], "__nfObject2");
        for profile in [
            SwfPublishProfile::FlashPlayer9Avm2,
            SwfPublishProfile::FlashPlayer10Avm2,
        ] {
            let (bytes, report) = publish_swf_bytes(
                &project,
                &SwfPublishOptions {
                    profile,
                    ..options()
                },
            )
            .unwrap();
            assert_eq!(report.blocking_count(), 0);
            for text in [
                "addEventListener",
                "removeEventListener",
                "addedToStage",
                "removedFromStage",
                "enterFrame",
                "click",
                "currentTarget",
                "anonymous-click",
                "named-click",
                "__nfObject2",
            ] {
                assert!(contains(&bytes, text), "{text}");
            }
            let playback = play_swf_bytes(&bytes, 3).unwrap();
            let frames = &playback.frames_executed;
            assert_eq!(frames[0].display_list[0].name, "__nfObject2");
            assert_eq!(frames[2].display_list[0].name, "__nfObject1");
            assert_ne!(
                frames[0].display_list[0].depth,
                frames[2].display_list[0].depth
            );
        }
    }

    #[test]
    fn invalid_event_code_blocks_except_for_explicit_visuals_only() {
        let mut project = Project::blank();
        project.symbols[0].timeline.layers[0].keyframes[0].elements =
            vec![scripted_art("broken", "button", "var = ;")];
        let report = preflight_swf_publish(&project, &options());
        assert!(
            report
                .blocking_items()
                .into_iter()
                .any(|issue| issue.code == "swf_avm2_object_script_invalid"
                    && issue.location.contains("broken"))
        );
        let (bytes, _) = publish_swf_bytes(
            &project,
            &SwfPublishOptions {
                scriptless_mode: true,
                ..options()
            },
        )
        .unwrap();
        assert!(!contains(&bytes, "__nfEvents"));
    }

    #[test]
    fn draw_path_literal_vector_conversion_requires_a_known_graphics_receiver() {
        for (import, native) in [("flash.display.Shape", true), ("custom.Shape", false)] {
            let mut project = Project::blank();
            let source = format!(
                "import {import}; var layer:Shape = new Shape(); layer.graphics.drawPath([1,2], [0,0,5,8]);"
            );
            project.symbols[0].timeline.layers[0].keyframes[0].elements =
                vec![scripted_art("path", "button", &source)];
            let (bytes, _) = publish_swf_bytes(&project, &options()).unwrap();
            assert_eq!(contains(&bytes, "__AS3__.vec"), native);
        }
    }
}
