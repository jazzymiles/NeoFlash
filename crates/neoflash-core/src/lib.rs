//! Document model and deterministic authoring/runtime evaluation shared by desktop and web.
mod mask_composition;
mod mask_coverage;
pub use mask_coverage::MaskCoverage;
pub mod accessibility;
mod amf;
pub mod as2_binding;
pub mod as2_boxing;
pub mod as2_capture;
pub mod as2_connections;
pub mod as2_data;
pub mod as2_files;
pub mod as2_locale;
pub mod as2_media;
pub mod as2_object;
pub mod as2_platform;
pub mod as2_services;
pub mod as2_sound;
pub mod as2_stage;
pub mod as2_strings;
pub mod as2_text;
pub mod as2_transitions;
pub mod as2_variables;
pub mod as2_xml;
pub mod as2d_geom;
pub mod as3_air;
pub mod as3_collections;
pub mod as3_fte_3d;
pub mod as3_geom;
pub mod as3_media_events;
pub mod as3_net_sys;
pub mod as3_object;
pub mod as3_sound_media;
pub mod as3_strings;
pub mod as_binary;
pub mod as_broadcaster;
pub mod as_date;
pub mod as_easing;
pub mod as_events;
pub mod as_math;
pub mod as_number_format;
pub mod as_timers;
mod authored_layers;
mod authored_playback;
mod authoring_geometry;
pub mod avi;
pub mod bitmap_trace;
pub mod bundle;
mod clipboard;
mod demo;
mod evaluate;
pub mod extensions;
mod filters;
mod geometry;
mod history;
pub mod i18n;
pub mod ik;
pub mod ik_puppet_3d;
pub mod jsfl;
mod library_folders;
pub mod merge_drawing;
pub mod model;
pub mod motion_tools;
mod pixels;
mod resource_image;
mod resources;
mod runtime;
mod runtime_graph;
mod runtime_graphics;
mod runtime_lifecycle;
mod scenes;
pub mod sha256;
mod shape_tween;
pub mod swf_jpeg;
pub mod swf_video;
mod text;
mod timeline_edit;
mod timeline_sound;
pub mod timeline_video;
mod validation;
pub mod vector_effects;
mod xml;

pub use accessibility::{
    AccessibilityDiagnostic, AccessibilityLivePoliteness, AccessibilityTreeNode,
    ContentAccessibleRole, DocumentAccessibility, ExtendedAccessibility,
    resolve_frame_accessibility_tree, validate_accessibility_tree,
};
pub use as3_fte_3d::Display3dPose;
pub use authored_layers::{
    AuthoredDraw, AuthoredHitIndex, AuthoredMaskGroup, AuthoredScene, evaluate_scene,
    evaluate_scene_with_buttons, evaluate_scene_with_frozen_clips,
    evaluate_scene_with_symbol_overrides, layer_effective_blend_mode,
    layer_effective_outline_color, layer_effectively_locked, layer_effectively_synced,
    layer_effectively_visible, layer_outline_color,
};
pub use authored_playback::AuthoredPlayback;
pub use authoring_geometry::{
    GapCloseResult, StrokeEraseResult, close_path_gaps, erase_path_stroke,
    erase_path_stroke_with_shape, square_sweep_polygon,
};
pub use avi::{
    AviFrameEntry, AviHeaderInfo, AviIndexedContainer, DecodedAviMedia, MAX_AVI_AUDIO_BYTES,
    build_minimal_mjpeg_avi, decode_avi_bytes, index_avi_container, inspect_avi_header,
    is_avi_bytes, probe_mp4_duration_ms, probe_video_bytes_duration_ms, probe_wav_duration_ms,
    wrap_pcm_as_wav,
};
pub use bundle::{
    NFLASH_BUNDLE_HEADER_BYTES, NFLASH_BUNDLE_MAGIC, NFLASH_BUNDLE_VERSION, NflashBundleEntry,
    NflashBundleManifest, NflashReadError, has_nflash_bundle_prefix, is_nflash_bundle_bytes,
    peek_nflash_file_budget, read_nflash_bytes,
};
pub use clipboard::{
    CLIPBOARD_PREFIX, ClipboardError, ClipboardPayload, MAX_CLIPBOARD_BYTES, PasteResult,
};
pub use evaluate::{
    DrawItem, EvaluatedInstancePose, GuidePath, InstancePoseError, affine_multiply,
    camera_layer_matrix, easing, effective_property_ease, evaluate, evaluate_instance_pose,
    guide_polyline, motion_path_polyline, motion_path_segment, motion_path_waypoints, motion_span,
    placement_start, property_value, sample_layer, sample_layer_at_fps,
    sample_layer_authored_pose_at_fps, sample_layer_for_keyframe_conversion_in_at_fps,
    sample_layer_in, sample_layer_in_at_fps, sample_timeline_camera, transform_matrix,
};
pub use extensions::{
    CURRENT_EXTENSION_API_VERSION, CURRENT_HOST_VERSION, CompatibilityReport, CompatibilityStatus,
    ContributedCommand, ContributedFilter, ContributedMenuItem, ContributedShortcut,
    ExportedExtensionArtifact, ExtensionArchiveEntry, ExtensionCapability, ExtensionContributions,
    ExtensionEntryKind, ExtensionError, ExtensionHostContextSnapshot, ExtensionHostInvocationGate,
    ExtensionPackageArchive, ExtensionPackageManifest, ExtensionSandboxPolicy, ForbiddenCapability,
    HostApiCall, HostApiResponse, NFEXT_FORMAT_MAGIC, NFEXT_PACKAGE_EXTENSION,
    ProposedDocumentTransaction, SandboxAuditEntry, SemVer, check_api_compatibility,
    check_api_compatibility_with_host, compute_archive_entries_sha256, is_valid_reverse_dns_id,
    parse_capability_token, sha256_digest, sha256_hex, validate_manifest,
};
pub use filters::{
    DisplacementSpec, FilterError, FilterPadding, FilterSpec, IDENTITY_COLOR_MATRIX,
    MAX_FILTER_PIXELS, MAX_OBJECT_FILTERS, RuntimeFilter, adjust_color_matrix, filter_padding,
    filter_rgba, filter_rgba_resolved, validate_filters,
};
pub use geometry::{
    FlattenOptions, FlattenedContour, GeometryError, MAX_PATH_COMMANDS, PathBounds,
    PathFingerprint, apply_asset_warp_to_element, apply_vector_modifier, deform_point_with_pins,
    evaluate_element_appearance, expand_pattern_brush_stroke, expand_variable_width_stroke,
    flatten_path, hit_test_path, invert_affine_matrix, nearest_path_segment, oval_path_commands,
    path_bounds, path_commands_fingerprint, paths_have_same_topology, polystar_path_commands,
    rectangle_path_commands, solve_ik_armature, subdivide_path_at, try_apply_asset_warp_to_element,
    try_expand_pattern_brush_stroke, validate_path_commands,
};
pub use history::{
    AuthoringCommandStep, AuthoringExtensionManifest, CommitBaseline, ExtensionPermission, History,
    MAX_COMMAND_STEPS, SavedCommand, apply_command_steps_to_elements,
};
pub use i18n::{
    CORE_UI_TRANSLATION_KEYS, CatalogCompletenessReport, DEFAULT_FALLBACK_LOCALE_TAG,
    LocaleFallbackChain, LocaleId, LocalizationError, LocalizationLookupResult,
    LocalizationRegistry, LocalizedMessage, MissingPluralForm, PlaceholderMismatch, PluralCategory,
    TranslationCatalog, builtin_en_us_catalog, builtin_localization_registry,
    builtin_ru_ru_catalog, extract_placeholders, interpolate_template, is_valid_translation_key,
    required_plural_categories_for_language, select_plural_category, verify_catalog_completeness,
};
pub use ik::bake_armature_to_keyframes;
pub use ik_puppet_3d::{
    DecoEffectKind, IkBoneWeight, IkJointSpec, IkShapeSkin, IkVertexBinding, SprayBrushConfig,
    WarpMesh, auto_bind_shape_to_armature, bind_vertices_to_bone, build_asset_warp_mesh,
    compute_bone_world_poses, deform_shape_with_ik_skin, extract_path_control_points,
    generate_deco_elements, generate_spray_brush_along_points, project_element_3d,
    solve_ik_armature_fabrik_ccd, step_ik_spring_physics, upsert_warp_pin,
};
pub use jsfl::{
    BatchRenameOptions, BatchRenameReport, BatchRenameScope, CHANGE_COLOR_JSFL_SCRIPT,
    ChangeColorOptions, ChangeColorReport, DocHandle, ElementHandle, FlFileCapabilities,
    FrameHandle, ItemHandle, JsflAuthoringState, JsflDiagnostic, JsflFileSystem, JsflLimits,
    JsflResult, JsflSandbox, JsflValue, KeyframeColorSideIndex, LayerHandle, MemoryJsflFileSystem,
    ProjectColorCache, ProjectColorEntry, StdJsflFileSystem, TimelineHandle,
    batch_rename_library_and_instances, change_project_color, collect_element_colors_with_cache,
    collect_project_colors, collect_project_colors_scoped, element_uses_color_with_cache,
    run_change_color_jsfl,
};
pub use library_folders::valid_library_folder;
pub use merge_drawing::{
    BooleanOp, BrushPaintMode, apply_brush_stroke_with_mode, apply_merge_shape_to_keyframe,
    boolean_paths, boolean_rings, combine_elements_boolean, decompose_element_to_merge_parts,
    element_world_commands, erase_merge_geometry_with_metric, erase_merge_geometry_with_shape,
    erase_merge_geometry_with_sweep, flatten_closed_rings, flatten_stroke_polylines, is_merge_fill,
    is_merge_stroke, lasso_split_merge_fills, merge_connected_stroke_ids,
    merge_fill_adjacent_stroke_ids, paint_bucket_planar_face, paint_bucket_planar_face_in_metric,
    point_in_rings, remerge_moved_elements_in_keyframe, slice_fill_rings_with_polylines,
    slice_fill_with_stroke, split_bezier_path_with_segments, split_merge_geometry_by_polygon,
    split_polyline_with_segments, sub_arc_bezier_command, trim_polyline_inside_fill,
    try_combine_elements_boolean,
};
pub use model::*;
pub use motion_tools::{
    MotionSketchSample, PreviewWorkArea, PropertyExpression, StageSnapshotAB, TimelineMarker,
    WigglerConfig, WigglerDimension, WigglerNoiseKind, apply_keyframe_property_expressions,
    apply_wiggler_to_keyframes, capture_motion_sketch_to_keyframes, deterministic_smooth_noise,
    evaluate_property_expression, smooth_motion_keyframes,
};
pub use pixels::{
    As2BitmapCommand, BitmapError, BitmapRect, MAX_BITMAP_BYTES, MAX_BITMAP_DIMENSION,
    PixelDescriptor, PixelRef, PixelSnapping, PixelWrite,
};
pub use resource_image::DecodedImage;
pub use resources::{
    BitmapCompression, BitmapExportSettings, MAX_BUNDLE_RESOURCE_BYTES,
    MAX_BUNDLE_RESOURCE_TOTAL_BYTES, MAX_BUNDLE_RESOURCES, MAX_NFLASH_BUNDLE_BYTES,
    MAX_PROJECT_JSON_BYTES, MAX_RESOURCE_BYTES, MAX_RESOURCE_TOTAL_BYTES, MAX_RESOURCES,
    ResourceError, ResourcePayload, ResourceUnit, ResourceVideoSource, SoundCompression,
    SoundExportQuality, SoundExportSettings, VALID_AUDIO_BIT_RATES_KBPS, VALID_JPEG_QUALITY_RANGE,
};
pub use runtime::{
    AccessibleNode, DisplayNode, FrameLabel, PlaybackCommand, Player, ScriptDispatch, ScriptEvent,
    TimelineMetadata,
};
pub use runtime_graph::{
    AlphaClipComponent, As2AccProps, As2AccUpdateEntry, ClipComponent, ColorTransform,
    DisplayError, DisplayEvent, DisplayInputState, DisplayMutation, DynamicKind, LoaderMutation,
    MAX_DYNAMIC_OBJECTS, MaskBitmapMapping, MaskResourceBitmap, MountedPublishResult,
    MutationResult, ObjectRef, RuntimeAccessibleNode, RuntimeAlphaMask, RuntimeClip,
    RuntimeDrawItem, RuntimeDrawKind, RuntimeFilterGroup, RuntimeObject, RuntimeScriptDispatch,
    RuntimeSnapshot, ScrollRect, StageMutation, VideoState,
};
pub use runtime_graphics::{
    BitmapFillSpec, BitmapPaint, GradientKind, GradientPaint, GradientSpec, GradientSpread,
    GradientStop, GraphicsOp, LineCaps, LineJoints, LineScaleMode, MAX_GRAPHICS_COMMANDS,
    MAX_GRAPHICS_OPS, default_miter_limit, hit_test_styled_stroke, is_default_miter_limit,
};
pub use runtime_lifecycle::{
    LifecyclePhase, LifecycleStep, MAX_LIFECYCLE_DEPTH, MAX_LIFECYCLE_STEPS,
};
pub use scenes::{
    GotoFrame, GotoRequest, SceneMetadata, SceneRange, flatten_scenes, flatten_scenes_cow,
    flatten_scenes_with_ranges, resolve_goto, scene_ranges, scene_step, swf_label_layers,
};
pub use shape_tween::{
    DEFAULT_HINT_VERTEX_SNAP_RADIUS, MAX_SHAPE_TWEEN_SEGMENTS, ShapeHintContour, ShapeHintGeometry,
    active_shape_hint_labels, default_shape_hint_uv, is_default_unplaced_uv, same_closed_outline,
    shape_tween_elements, shape_tween_elements_with_hints, weld_merge_strokes_for_tween,
};
pub use swf_jpeg::{
    DecodedSwfBitmap, MAX_SWF_BITMAP_DIMENSION, MAX_SWF_BITMAP_RAW_BYTES,
    decode_swf_jpeg_bitmap_tag, decode_swf_jpeg_with_alpha, normalize_swf_image_stream,
};
pub use text::*;
pub use timeline_edit::{
    FrameClipboard, FrameLayerClip, FrameRange, TimelineEdit, copy_frames, edit_frames,
    frame_delta_ms, sample_keyframe_for_conversion_in_at_fps, split_stream_sound_at,
    split_video_span_at, sync_layer_symbol, sync_layer_symbols,
};
pub use timeline_sound::{
    MAX_WAVEFORM_BUCKETS, ScrubSoundSlice, SoundCommand, WaveformPeaks, compute_lip_sync_keyframes,
    envelope_gains, sample_waveform_peaks, scrub_sound_slices, sound_span_end,
    timeline_sound_resources, wav_waveform_peaks,
};
pub use timeline_video::{
    ResolvedVideoPlacement, TimelineVideoSpan, TimelineVideoTracker, VideoCodecDiagnostic,
    VideoCommand, VideoCuePoint, VideoCuePointKind, VideoSyncMode, clamp_or_loop_video_time_ms,
    collect_crossed_cue_points, collect_crossed_cue_points_wrapped, compute_frame_video_time_ms,
    compute_trimmed_video_time_ms, effective_video_span_at_frame,
    effective_video_span_for_element_at_frame, inspect_video_resource,
    resolve_draw_item_video_placement, resolve_scene_video_placements,
    try_collect_external_video_assets, try_strip_non_embedded_video_bytes,
};
pub use validation::{ProjectError, ValidationIssue, validate};
pub use vector_effects::{
    ElementVectorEffects, EnvelopeWarp, EnvelopeWarpPreset, FreeformGradient, FreeformGradientLine,
    FreeformGradientPoint, GradientMesh, GradientMeshPatchVertex, MAX_PROCEDURAL_VECTOR_EFFECTS,
    MAX_VECTOR_MESH_PATCHES, MAX_VECTOR_MESH_TRIANGLES, PerspectiveGridSpec, PerspectivePlane,
    ProceduralVectorEffect, TessellatedColorMesh, VectorBlendSpacing, VectorBlendSpec,
    VectorMeshPaint, VectorMeshPatch, VectorMeshTriangle, apply_envelope_warp_to_path,
    apply_envelope_warp_to_point, apply_procedural_effect_to_path, expand_vector_effects,
    generate_vector_blend_steps, sample_freeform_gradient, try_apply_procedural_effect_to_path,
};
pub use xml::{
    MAX_XML_ATTRIBUTES, MAX_XML_BYTES, MAX_XML_DEPTH, MAX_XML_ITEMS, MAX_XML_NAME_BYTES,
    MAX_XML_STRING_BYTES, XmlAttribute, XmlDeclaration, XmlErrorKind, XmlName, XmlNode,
    XmlNodeKind, XmlParseError, XmlParseTree, parse_xml,
};

pub use amf::{
    AmfDecoded, AmfError, AmfGraph, AmfNode, AmfValue, ExternalizableOffsetReader,
    ExternalizableReader, MAX_AMF_BYTES, MAX_AMF_JSON_BYTES, amf_decode, amf_encode,
};
