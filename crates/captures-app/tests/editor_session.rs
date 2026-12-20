use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

use captures_history::editor_draft::FontBytes;

use captures_app::{
    editor::{
        AnnotationStylePatch, Element, ImageOrientation, LayerEdit, OptionalNullable, Point, Rect,
    },
    editor_session::{EditorSession, ImportImage, OpenRequest, PlatformFonts, Request},
};
use captures_capture::CaptureMode;
use image::{Rgba, RgbaImage};
use serde_json::json;

fn setup() -> (tempfile::TempDir, String, RgbaImage) {
    let data = tempfile::tempdir().unwrap();
    let image = RgbaImage::from_fn(7, 3, |x, y| Rgba([x as u8 * 31, y as u8 * 71, 19, 255]));
    let capture =
        captures_app::persist_screenshot(&data.path().join("history"), &image, CaptureMode::Region)
            .unwrap();
    (data, capture.entry.id, image)
}

fn open(root: &Path, id: &str) -> Result<EditorSession, String> {
    EditorSession::open(OpenRequest {
        history_root: root.join("history"),
        drafts_root: root.join("drafts"),
        artifact_id: id.into(),
        source_artifact_id: None,
    })
}

fn crop() -> Request {
    Request::Crop {
        rect: Rect {
            x: 2.,
            y: 1.,
            width: 4.,
            height: 2.,
        },
    }
}

fn image_transform(id: &str, transform: &str) -> Request {
    serde_json::from_value(json!({
        "operation": "layer",
        "id": id,
        "edit": {
            "action": "image_transform",
            "transform": transform,
        },
    }))
    .unwrap()
}

#[test]
fn drawing_preview_renders_shadow_pixels_without_publishing_or_consuming_redo() {
    let data = tempfile::tempdir().unwrap();
    let source = RgbaImage::from_pixel(64, 48, Rgba([40, 110, 166, 255]));
    let capture = captures_app::persist_screenshot(
        &data.path().join("history"),
        &source,
        CaptureMode::Region,
    )
    .unwrap();
    let mut editor = open(data.path(), &capture.entry.id).unwrap();
    editor
        .execute(Request::SetBackground {
            color: Some("#d4e5f6".into()),
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    let snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    assert!(editor.snapshot().can_redo);
    let pixels = editor.pixels();
    let encoded = editor.encode_export(png_export_options()).unwrap();
    let drawing = json!({"operation":"create_open_shape", "shape":"line",
        "start":{"x":20,"y":10}, "end":{"x":50,"y":10}, "opacity":100,
        "style":{"color":"#123456", "fill":null, "strokeWidth":4,
            "dropShadow":true, "dropShadowStyle":{"color":"#f0c040", "opacity":100,
                "blur":0,"offsetX":-3,"offsetY":9}}});
    let preview = editor
        .preview_drawing(serde_json::from_value(drawing.clone()).unwrap())
        .unwrap();
    assert_eq!(preview.get_pixel(35, 10).0, [18, 52, 86, 255]);
    assert_eq!(preview.get_pixel(32, 19).0, [240, 192, 64, 255]);
    assert_eq!(preview.get_pixel(1, 1).0, [40, 110, 166, 255]);
    for rejected in [
        Request::SaveDraft { updated_at_ms: 1 },
        crop(),
        Request::Undo,
    ] {
        assert!(editor.preview_drawing(rejected).is_err());
    }
    assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), snapshot);
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    assert_eq!(editor.encode_export(png_export_options()).unwrap(), encoded);
    assert!(!data.path().join("drafts").exists());
    editor
        .execute(serde_json::from_value(drawing).unwrap())
        .unwrap();
    assert_eq!(*preview, *editor.pixels());
    editor.execute(Request::Undo).unwrap();
    assert_eq!(
        *pixels,
        *editor.pixels(),
        "one commit, one undo despite preview renders"
    );
    drop(editor);
    assert_eq!(
        preview.get_pixel(32, 19).0,
        [240, 192, 64, 255],
        "preview owns its frame after close"
    );
}

#[test]
fn layer_gesture_previews_keep_canvas_pixels_history_redo_and_saved_draft_owned() {
    use captures_app::editor::ResizeHandle;
    use captures_app::editor_canvas::{CurveEdit, CurveHandle};
    let data = tempfile::tempdir().unwrap();
    let source = RgbaImage::from_pixel(64, 48, Rgba([40, 110, 166, 255]));
    let capture = captures_app::persist_screenshot(
        &data.path().join("history"),
        &source,
        CaptureMode::Region,
    )
    .unwrap();
    let mut editor = open(data.path(), &capture.entry.id).unwrap();
    editor
        .execute(
            serde_json::from_value(json!({"operation":"create_open_shape", "shape":"line",
        "start":{"x":10,"y":12}, "end":{"x":40,"y":12},
        "style":{"color":"#123456", "strokeWidth":4}}))
            .unwrap(),
        )
        .unwrap();
    let id = editor
        .snapshot()
        .document
        .elements
        .last()
        .unwrap()
        .base()
        .id
        .clone();
    editor
        .execute(Request::SetBackground {
            color: Some("#d4e5f6".into()),
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    editor
        .execute(Request::SaveDraft {
            updated_at_ms: 1357,
        })
        .unwrap();
    let snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    let pixels = editor.pixels();
    let encoded = editor.encode_export(png_export_options()).unwrap();
    let manifest = data
        .path()
        .join("drafts")
        .join(&capture.entry.id)
        .join("manifest.json");
    let draft = fs::read(&manifest).unwrap();
    assert!(editor.snapshot().can_redo);

    // Independent interior pixels distinguish every transform from the accepted
    // horizontal stroke. Corner resize maps its centre to (31,20); quarter-turn
    // rotates it around (25,12); a moved endpoint passes through (25,21).
    for (edit, point) in [
        (
            LayerEdit::DragMove {
                delta_x: 7.,
                delta_y: 9.,
                display_scale: 1.,
            },
            (32, 21),
        ),
        (
            LayerEdit::Rotate {
                radians: std::f64::consts::FRAC_PI_2,
            },
            (25, 20),
        ),
        (
            LayerEdit::Resize {
                handle: ResizeHandle::Se,
                current: Point { x: 54., y: 30. },
                display_scale: 1.,
                lock_aspect: false,
            },
            (30, 20),
        ),
        (
            LayerEdit::Curve {
                edit: CurveEdit::Move {
                    handle: CurveHandle::Start,
                    point: Point { x: 10., y: 30. },
                },
            },
            (25, 21),
        ),
    ] {
        let published_pixels = editor.pixels();
        let frame = editor
            .preview_drawing(Request::Layer {
                id: id.clone(),
                edit: edit.clone(),
            })
            .unwrap();
        assert_eq!(frame.dimensions(), (64, 48));
        assert_eq!(frame.get_pixel(point.0, point.1).0, [18, 52, 86, 255]);
        assert_eq!(pixels.get_pixel(point.0, point.1).0, [40, 110, 166, 255]);
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), snapshot);
        assert!(Arc::ptr_eq(&published_pixels, &editor.pixels()));
        assert_eq!(editor.encode_export(png_export_options()).unwrap(), encoded);
        assert_eq!(fs::read(&manifest).unwrap(), draft);
        // Release remains one normal edit, with no preview steps in Undo.
        editor
            .execute(Request::Layer {
                id: id.clone(),
                edit,
            })
            .unwrap();
        assert_eq!(*frame, *editor.pixels());
        editor.execute(Request::Undo).unwrap();
        assert_eq!(*pixels, *editor.pixels());
    }
    // A fully lost layer is clipped during preview, not auto-expanded/rebased.
    // Repeated previews always start at the published document, not each other.
    for delta in [-90., 90., -91., 91.] {
        let published_pixels = editor.pixels();
        let frame = editor
            .preview_drawing(Request::Layer {
                id: id.clone(),
                edit: LayerEdit::DragMove {
                    delta_x: delta,
                    delta_y: 0.,
                    display_scale: 1.,
                },
            })
            .unwrap();
        assert_eq!(*frame, source);
        assert_eq!(
            serde_json::to_value(editor.snapshot())
                .unwrap()
                .get("document"),
            snapshot.get("document")
        );
        assert!(Arc::ptr_eq(&published_pixels, &editor.pixels()));
        assert_eq!(fs::read(&manifest).unwrap(), draft);
    }
    for edit in [
        LayerEdit::Delete,
        LayerEdit::Opacity { opacity: 20. },
        LayerEdit::Curve {
            edit: CurveEdit::Bend { bend: 0.5 },
        },
    ] {
        assert!(
            editor
                .preview_drawing(Request::Layer {
                    id: id.clone(),
                    edit
                })
                .is_err()
        );
    }
    assert!(
        editor
            .preview_drawing(Request::Layer {
                id: "missing".into(),
                edit: LayerEdit::Rotate { radians: 0.5 }
            })
            .is_err()
    );
    assert_eq!(fs::read(&manifest).unwrap(), draft);
}

#[test]
fn combine_commands_publish_owned_rasters_and_preserve_history_and_drafts() {
    let (data, artifact_id, _) = setup();
    let mut editor = open(data.path(), &artifact_id).unwrap();
    let original_id = editor.snapshot().document.elements[0].base().id.clone();
    editor
        .execute(Request::Layer {
            id: original_id.clone(),
            edit: LayerEdit::Lock { locked: false },
        })
        .unwrap();
    let red = editor
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(7, 3, Rgba([255, 0, 0, 128])),
            name: "red.png".into(),
            selected_id: None,
            point: None,
        })
        .unwrap();
    let blue = editor
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(7, 3, Rgba([0, 0, 255, 128])),
            name: "blue.png".into(),
            selected_id: None,
            point: None,
        })
        .unwrap();
    let snapshot = editor.snapshot();
    assert!(snapshot.merge_down_ids.contains(&blue.as_str()));
    assert!(snapshot.can_merge_visible);
    assert!(snapshot.can_flatten);

    editor
        .execute(Request::Layer {
            id: original_id.clone(),
            edit: LayerEdit::Visibility { visible: false },
        })
        .unwrap();
    let expected = editor.pixels();
    editor
        .execute(Request::MergeVisible {
            new_id: "visible-raster".into(),
        })
        .unwrap();
    assert_eq!(&*editor.pixels(), &*expected);
    let document = editor.snapshot().document;
    assert_eq!(document.elements.len(), 2);
    assert_eq!(document.elements[0].base().id, original_id);
    assert_eq!(document.elements[1].base().id, "visible-raster");
    let Element::Image(merged) = &document.elements[1] else {
        panic!("merge output must be an image")
    };
    assert_eq!(merged.name, "Merged");
    assert_eq!(
        (merged.natural_width, merged.natural_height),
        (document.width, document.height)
    );

    editor.execute(Request::Undo).unwrap();
    assert_eq!(&*editor.pixels(), &*expected);
    assert!(editor.snapshot().can_redo);
    let before = editor.snapshot().document.clone();
    let frame = editor.pixels();
    assert!(
        editor
            .execute(Request::MergeDown {
                id: "stale".into(),
                new_id: red.clone(),
            })
            .is_err()
    );
    assert_eq!(editor.snapshot().document, &before);
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));

    editor.execute(Request::Redo).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 41 })
        .unwrap();
    let reopened = open(data.path(), &artifact_id).unwrap();
    assert_eq!(reopened.snapshot().document, editor.snapshot().document);
    assert_eq!(reopened.pixels(), editor.pixels());
}

#[test]
fn merge_down_forces_hidden_pair_and_flatten_bakes_background() {
    let (data, artifact_id, _) = setup();
    let mut editor = open(data.path(), &artifact_id).unwrap();
    let bottom = editor.snapshot().document.elements[0].base().id.clone();
    editor
        .execute(Request::Layer {
            id: bottom.clone(),
            edit: LayerEdit::Lock { locked: false },
        })
        .unwrap();
    let top = editor
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(7, 3, Rgba([255, 255, 0, 255])),
            name: "top.png".into(),
            selected_id: None,
            point: None,
        })
        .unwrap();
    let visible_pair = editor.pixels();
    let bottom_name = match &editor.snapshot().document.elements[0] {
        Element::Image(image) => image.name.clone(),
        _ => unreachable!(),
    };
    editor
        .execute(Request::Layer {
            id: top.clone(),
            edit: LayerEdit::Visibility { visible: false },
        })
        .unwrap();
    editor
        .execute(Request::MergeDown {
            id: top,
            new_id: "pair".into(),
        })
        .unwrap();
    let Element::Image(pair) = &editor.snapshot().document.elements[0] else {
        panic!("merge output must be an image")
    };
    assert_eq!(pair.name, bottom_name);
    assert_eq!(editor.pixels(), visible_pair);

    editor
        .execute(Request::SetBackground {
            color: Some("#123456".into()),
        })
        .unwrap();
    editor
        .execute(Request::Flatten {
            new_id: "flat".into(),
        })
        .unwrap();
    let document = editor.snapshot().document;
    assert!(document.background.is_none());
    assert_eq!(document.elements.len(), 1);
    let Element::Image(flattened) = &document.elements[0] else {
        panic!("flatten output must be an image")
    };
    assert!(flattened.base.locked);
    assert_eq!(flattened.source, "background");
    assert_eq!(flattened.name, "Flattened");
}

#[test]
fn combining_partial_alpha_retains_hidden_slots_and_flattens_only_visible_pixels() {
    let (data, artifact_id, _) = setup();
    let mut editor = open(data.path(), &artifact_id).unwrap();
    for (name, pixel) in [("red", [255, 0, 0, 128]), ("blue", [0, 0, 255, 128])] {
        editor
            .import_image(ImportImage {
                pixels: RgbaImage::from_pixel(2, 1, Rgba(pixel)),
                name: name.into(),
                selected_id: None,
                point: None,
            })
            .unwrap();
    }
    let mut document = editor.snapshot().document.clone();
    document.width = 7.;
    document.height = 3.;
    document.background = None;
    document
        .extra
        .insert("futureDocument".into(), json!({"keep": 17}));
    for (index, element) in document.elements.iter_mut().enumerate() {
        let Element::Image(image) = element else {
            unreachable!()
        };
        image.base.id = ["hidden-bottom", "red", "blue"][index].into();
        image.base.visible = index != 0;
        image.base.locked = index != 2; // Visible ignores locks; Down must not.
        image.base.x = index as f64;
        image.base.y = 1.;
        image.width = 2.;
        image.height = 1.;
    }
    let mut middle = document.elements[0].clone();
    let Element::Image(image) = &mut middle else {
        unreachable!()
    };
    image.base.id = "hidden-middle".into();
    document.elements.insert(2, middle);
    editor
        .execute(Request::Commit {
            document: document.clone(),
        })
        .unwrap();
    assert!(editor.snapshot().merge_down_ids.is_empty());
    editor
        .execute(Request::MergeVisible {
            new_id: "merged".into(),
        })
        .unwrap();
    let merged = editor.snapshot().document;
    assert_eq!(merged.extra, document.extra);
    assert_eq!(
        merged
            .elements
            .iter()
            .map(|e| e.base().id.as_str())
            .collect::<Vec<_>>(),
        ["hidden-bottom", "merged", "hidden-middle"]
    );
    // Known source-over pixels, not an expectation copied from render_frame.
    assert_eq!(editor.pixels().get_pixel(0, 0).0, [0, 0, 0, 0]);
    assert_eq!(editor.pixels().get_pixel(1, 1).0, [255, 0, 0, 128]);
    assert_eq!(editor.pixels().get_pixel(2, 1).0, [85, 0, 170, 192]);
    assert_eq!(editor.pixels().get_pixel(3, 1).0, [0, 0, 255, 128]);
    editor
        .execute(Request::SetBackground {
            color: Some("#123456".into()),
        })
        .unwrap();
    let before_flatten = editor.pixels();
    // The existing compositor truncates floating-point source-over channels
    // by up to one byte. Bound it against the independent ideal pixel, then
    // require flatten itself to preserve the complete rendered frame exactly.
    for (actual, ideal) in before_flatten
        .get_pixel(1, 1)
        .0
        .into_iter()
        .zip([137, 26, 43, 255])
    {
        assert!(actual.abs_diff(ideal) <= 1);
    }
    editor
        .execute(Request::Flatten {
            new_id: "flat".into(),
        })
        .unwrap();
    assert_eq!(editor.pixels(), before_flatten);
    assert_eq!(editor.snapshot().document.elements.len(), 1);
    assert_eq!(editor.snapshot().document.extra, document.extra);
    assert_eq!(editor.pixels().get_pixel(0, 0).0, [18, 52, 86, 255]);
    assert!(!editor.snapshot().can_flatten);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document.elements.len(), 3);
    let before = editor.snapshot().document.clone();
    let frame = editor.pixels();
    for request in [
        Request::MergeDown {
            id: "hidden-bottom".into(),
            new_id: "no-bottom".into(),
        },
        Request::MergeDown {
            id: "merged".into(),
            new_id: "locked-below".into(),
        },
        Request::MergeVisible {
            new_id: "only-one-visible".into(),
        },
        Request::Flatten {
            new_id: "merged".into(),
        },
        Request::Flatten { new_id: "".into() },
    ] {
        assert!(editor.execute(request).is_err());
        assert_eq!(editor.snapshot().document, &before);
        assert!(editor.snapshot().can_redo);
        assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    }
}

#[test]
fn layer_clipboard_is_a_stable_session_snapshot_with_transactional_offsets() {
    let (data, artifact_id, _) = setup();
    let mut editor = open(data.path(), &artifact_id).unwrap();
    let source_id = editor.snapshot().document.elements[0].base().id.clone();
    let Element::Image(source) = &editor.snapshot().document.elements[0] else {
        panic!("capture must open as an image layer")
    };
    let (source_x, source_y, source_name, source_src) = (
        source.base.x,
        source.base.y,
        source.name.clone(),
        source.src.clone(),
    );

    editor
        .execute(Request::CopyLayer {
            id: source_id.clone(),
        })
        .unwrap();
    assert!(editor.snapshot().can_paste_layer);
    assert!(!editor.snapshot().can_undo);

    // A stale copy is rejected without replacing the prior clipboard.
    assert!(
        editor
            .execute(Request::CopyLayer {
                id: "missing".into(),
            })
            .is_err()
    );
    editor
        .execute(Request::Layer {
            id: source_id.clone(),
            edit: LayerEdit::Lock { locked: false },
        })
        .unwrap();
    editor
        .execute(Request::Layer {
            id: source_id.clone(),
            edit: LayerEdit::Translate {
                delta_x: -3.,
                delta_y: 5.,
            },
        })
        .unwrap();
    editor
        .execute(Request::Layer {
            id: source_id.clone(),
            edit: LayerEdit::Delete,
        })
        .unwrap();

    // Rejected IDs do not consume the first offset or disturb redo/history.
    editor.execute(Request::Undo).unwrap();
    assert!(editor.snapshot().can_redo);
    let before = editor.snapshot().document.clone();
    let pixels = editor.pixels();
    assert!(
        editor
            .execute(Request::PasteLayer {
                new_id: source_id.clone(),
                after_id: None,
            })
            .is_err()
    );
    assert_eq!(editor.snapshot().document, &before);
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));

    editor
        .execute(Request::PasteLayer {
            new_id: "copy-one".into(),
            after_id: Some(source_id.clone()),
        })
        .unwrap();
    editor
        .execute(Request::PasteLayer {
            new_id: "copy-two".into(),
            after_id: Some("now-missing".into()),
        })
        .unwrap();
    let document = editor.snapshot().document;
    assert_eq!(
        document
            .elements
            .iter()
            .map(|element| element.base().id.as_str())
            .collect::<Vec<_>>(),
        [source_id.as_str(), "copy-one", "copy-two"]
    );
    for (id, offset) in [("copy-one", 24.), ("copy-two", 48.)] {
        let Element::Image(copy) = document
            .elements
            .iter()
            .find(|element| element.base().id == id)
            .unwrap()
        else {
            panic!("copy must remain an image")
        };
        assert_eq!(
            (copy.base.x, copy.base.y),
            (source_x + offset, source_y + offset)
        );
        assert!(!copy.base.locked && copy.base.visible);
        assert_eq!(copy.source, "imported");
        assert_eq!(copy.name, format!("{source_name} copy"));
        assert_eq!(copy.src, source_src);
    }
    editor.execute(Request::Undo).unwrap();
    assert!(
        editor
            .snapshot()
            .document
            .elements
            .iter()
            .all(|element| element.base().id != "copy-two")
    );

    editor
        .execute(Request::SaveDraft { updated_at_ms: 41 })
        .unwrap();
    let reopened = open(data.path(), &artifact_id).unwrap();
    assert!(!reopened.snapshot().can_paste_layer);
    assert!(serde_json::to_value(reopened.snapshot()).unwrap()["can_paste_layer"] == false);

    editor.execute(Request::DiscardDraft).unwrap();
    assert!(!editor.snapshot().can_paste_layer);
}

#[test]
fn paste_render_failure_preserves_clipboard_history_pixels_and_saved_draft() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    let Element::Image(image) = &mut document.elements[0] else {
        panic!()
    };
    // A legacy hidden layer may carry paint unsupported by the renderer.
    // Pasting makes it visible, which must reject before publishing history.
    image.base.visible = false;
    image.base.blend_mode = "future-blend".into();
    let source = image.base.id.clone();
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 11.,
            height: 5.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 71 })
        .unwrap();
    let pixels = editor.pixels();
    let before = editor.snapshot().document.clone();
    editor.execute(Request::CopyLayer { id: source }).unwrap();
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    assert!(editor.snapshot().can_redo && !editor.snapshot().unsaved_changes);
    let error = editor
        .execute(Request::PasteLayer {
            new_id: "rejected".into(),
            after_id: None,
        })
        .unwrap_err();
    assert!(error.contains("unsupported blend mode"), "{error}");
    assert!(editor.snapshot().can_paste_layer && editor.snapshot().can_redo);
    assert!(!editor.snapshot().unsaved_changes);
    assert_eq!(editor.snapshot().document, &before);
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    assert_eq!(open(data.path(), &id).unwrap().snapshot().document, &before);
}

#[test]
fn layer_clipboards_are_isolated_between_open_sessions() {
    let (data, artifact_id, _) = setup();
    let mut first = open(data.path(), &artifact_id).unwrap();
    let mut second = open(data.path(), &artifact_id).unwrap();
    let id = first.snapshot().document.elements[0].base().id.clone();
    first.execute(Request::CopyLayer { id }).unwrap();
    assert!(first.snapshot().can_paste_layer);
    assert!(!second.snapshot().can_paste_layer);
    let retained = first.copied_layer().unwrap();
    drop(first);
    let before = second.snapshot().document.clone();
    assert!(
        second
            .execute(Request::PasteRetainedLayer {
                clipboard: retained,
                new_id: "foreign".into(),
                after_id: None,
            })
            .is_err()
    );
    assert_eq!(second.snapshot().document, &before);
    assert!(!second.snapshot().can_undo);
}

#[test]
fn retained_copy_keeps_contents_and_offsets_across_new_copy_and_rejects_reset() {
    let (data, artifact_id, _) = setup();
    let mut editor = open(data.path(), &artifact_id).unwrap();
    let source = editor.snapshot().document.elements[0].base().id.clone();
    editor
        .execute(Request::CopyLayer { id: source.clone() })
        .unwrap();
    let retained = editor.copied_layer().unwrap();
    editor
        .execute(Request::Layer {
            id: source.clone(),
            edit: LayerEdit::Lock { locked: false },
        })
        .unwrap();
    editor
        .execute(Request::Layer {
            id: source.clone(),
            edit: LayerEdit::Translate {
                delta_x: 13.,
                delta_y: -7.,
            },
        })
        .unwrap();
    editor
        .execute(Request::CopyLayer { id: source.clone() })
        .unwrap();
    let before = editor.snapshot().document.clone();
    for (id, expected) in [("retained-one", (24., 24.)), ("retained-two", (48., 48.))] {
        // Failure must not consume this retained generation's successful offset.
        assert!(
            editor
                .execute(Request::PasteRetainedLayer {
                    clipboard: retained.clone(),
                    new_id: source.clone(),
                    after_id: None,
                })
                .is_err()
        );
        editor
            .execute(Request::PasteRetainedLayer {
                clipboard: retained.clone(),
                new_id: id.into(),
                after_id: None,
            })
            .unwrap();
        let pasted = editor.snapshot().document.elements.last().unwrap().base();
        assert_eq!((pasted.x, pasted.y), expected);
    }
    editor
        .execute(Request::PasteLayer {
            new_id: "latest-copy".into(),
            after_id: None,
        })
        .unwrap();
    let pasted = editor.snapshot().document.elements.last().unwrap().base();
    assert_eq!(
        (pasted.x, pasted.y),
        (37., 17.),
        "the latest copy has its own first offset"
    );
    for _ in 0..3 {
        editor.execute(Request::Undo).unwrap();
    }
    assert_eq!(editor.snapshot().document, &before);
    editor.execute(Request::DiscardDraft).unwrap();
    let reset = editor.snapshot().document.clone();
    assert!(
        editor
            .execute(Request::PasteRetainedLayer {
                clipboard: retained,
                new_id: "stale".into(),
                after_id: None,
            })
            .is_err()
    );
    assert_eq!(editor.snapshot().document, &reset);
    assert!(!editor.snapshot().can_undo);
}

#[test]
fn copied_image_survives_deletion_and_renders_owned_pixels_without_touching_capture() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 90.,
            height: 70.,
        })
        .unwrap();
    let source_id = editor.snapshot().document.elements[0].base().id.clone();
    editor
        .execute(Request::CopyLayer {
            id: source_id.clone(),
        })
        .unwrap();
    editor
        .execute(Request::Layer {
            id: source_id.clone(),
            edit: LayerEdit::Lock { locked: false },
        })
        .unwrap();
    editor
        .execute(Request::Layer {
            id: source_id,
            edit: LayerEdit::Delete,
        })
        .unwrap();
    editor
        .execute(Request::PasteLayer {
            new_id: "restored-copy".into(),
            after_id: None,
        })
        .unwrap();
    assert_eq!(editor.snapshot().document.elements.len(), 1);
    assert_eq!(editor.pixels().get_pixel(24, 24), original.get_pixel(0, 0));
    assert_eq!(editor.pixels().get_pixel(30, 26), original.get_pixel(6, 2));
    editor
        .execute(Request::SaveDraft { updated_at_ms: 51 })
        .unwrap();
    assert_eq!(open(data.path(), &id).unwrap().pixels(), editor.pixels());
    assert_eq!(
        image::open(data.path().join("history").join(&id).join("capture.png"))
            .unwrap()
            .to_rgba8(),
        original
    );
}

#[test]
fn initial_text_size_uses_capture_short_axis_rounding_and_clamps_not_draft_canvas() {
    // Expected values independently taken from Tauri's capture-loading rule.
    for (width, height, expected) in [
        (640, 360, 24.),
        (900, 445, 24.),
        (900, 446, 25.),
        (1200, 699, 38.),
        (1200, 700, 39.),
        (700, 1200, 39.),
        (1500, 1299, 71.),
        (1500, 1300, 72.),
        (1500, 1400, 72.),
    ] {
        let data = tempfile::tempdir().unwrap();
        let image = RgbaImage::from_pixel(width, height, Rgba([31, 73, 19, 255]));
        let capture = captures_app::persist_screenshot(
            &data.path().join("history"),
            &image,
            CaptureMode::Region,
        )
        .unwrap();
        let mut editor = open(data.path(), &capture.entry.id).unwrap();
        assert_eq!(
            editor.snapshot().initial_text_size,
            expected,
            "{width}×{height}"
        );
        assert_eq!(
            serde_json::to_value(editor.snapshot()).unwrap()["initial_text_size"],
            expected
        );
        editor
            .execute(Request::ResizeCanvas {
                width: 5.,
                height: 4.,
            })
            .unwrap();
        assert_eq!(editor.snapshot().initial_text_size, expected);
        editor
            .execute(Request::SaveDraft { updated_at_ms: 31 })
            .unwrap();
        let reopened = open(data.path(), &capture.entry.id).unwrap();
        assert_eq!(reopened.snapshot().document.width, 5.);
        assert_eq!(
            reopened.snapshot().initial_text_size,
            expected,
            "restored draft"
        );
    }
}

#[test]
fn initial_annotation_controls_match_shipping_without_following_document_edits() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    // Independently copied from Tauri's defaultStyle, not the Rust factory.
    let expected = serde_json::json!({
        "color": "#ff3b5c", "fill": "#ff3b5c", "strokeWidth": 8.0,
        "strokeEnabled": false, "dropShadow": false,
    });
    let snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    assert_eq!(snapshot["initial_annotation_style"], expected);
    assert_eq!(
        snapshot["initial_arrow_stroke_width"],
        captures_app::editor::DEFAULT_ARROW_STROKE_WIDTH
    );
    editor
        .execute(Request::CreateClosedShape {
            create: captures_app::editor::ClosedShapeCreate {
                shape: captures_app::editor::ClosedShapeKind::Rectangle,
                start: Point { x: 1., y: 1. },
                end: Point { x: 5., y: 3. },
                style: captures_app::editor::ElementStyle {
                    color: "#123456".into(),
                    fill: None,
                    stroke_width: 13.,
                    stroke_enabled: Some(true),
                    ..Default::default()
                },
                opacity: 37.,
            },
        })
        .unwrap();
    let snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    assert_eq!(snapshot["initial_annotation_style"], expected);
    assert_eq!(
        snapshot["initial_arrow_stroke_width"],
        captures_app::editor::DEFAULT_ARROW_STROKE_WIDTH
    );
}

#[test]
fn trim_is_one_undo_step_preserves_pixels_redo_and_original_and_reopens() {
    let (data, id, original) = setup();
    let path = data.path().join("history").join(&id).join("capture.png");
    let original_file = fs::read(&path).unwrap();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 12.,
            height: 8.,
        })
        .unwrap();
    let enlarged = editor.snapshot().document.clone();
    let trim = || serde_json::from_value::<Request>(json!({"operation": "trim_canvas"})).unwrap();
    editor.execute(trim()).unwrap();
    assert_eq!(editor.pixels().as_ref(), &original);
    assert_eq!(
        (
            editor.snapshot().document.width,
            editor.snapshot().document.height
        ),
        (7., 3.)
    );
    assert_eq!(editor.snapshot().document.elements, enlarged.elements);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &enlarged);
    editor.execute(Request::Redo).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 11.,
            height: 6.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    let pixels = editor.pixels();
    editor.execute(trim()).unwrap();
    assert!(
        editor.snapshot().can_redo,
        "already-tight trim must preserve redo"
    );
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    editor
        .execute(Request::SaveDraft { updated_at_ms: 29 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, editor.snapshot().document);
    assert_eq!(reopened.pixels(), editor.pixels());
    assert_eq!(fs::read(path).unwrap(), original_file);
}

#[test]
fn trim_render_failure_keeps_accepted_frame_draft_and_redo() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 31 })
        .unwrap();
    let manifest = data.path().join("drafts").join(&id).join("manifest.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let mut off_canvas = value["document"]["elements"][0].clone();
    off_canvas["id"] = json!("overhanging-image");
    off_canvas["x"] = json!(-20_000);
    value["document"]["elements"]
        .as_array_mut()
        .unwrap()
        .push(off_canvas);
    fs::write(&manifest, serde_json::to_vec(&value).unwrap()).unwrap();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 8.,
            height: 4.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let pixels = editor.pixels();
    let persisted = fs::read(&manifest).unwrap();
    let error = editor.execute(Request::TrimCanvas).unwrap_err();
    assert!(error.contains("16384 pixels per side"), "{error}");
    assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    assert_eq!(fs::read(manifest).unwrap(), persisted);
}

#[test]
fn background_commands_preserve_layers_and_are_transactional_undoable_and_persisted() {
    let (data, id, original) = setup();
    let path = data.path().join("history").join(&id).join("capture.png");
    let original_file = fs::read(&path).unwrap();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 10.,
            height: 5.,
        })
        .unwrap();
    let layers = editor.snapshot().document.elements.clone();
    let set = |color: Option<&str>| {
        serde_json::from_value::<Request>(json!({
            "operation": "set_background", "color": color,
        }))
        .unwrap()
    };
    editor.execute(set(Some("#21436580"))).unwrap();
    assert_eq!(editor.pixels().get_pixel(9, 4), &Rgba([33, 67, 101, 128]));
    assert_eq!(editor.pixels().get_pixel(2, 1), original.get_pixel(2, 1));
    assert_eq!(editor.snapshot().document.elements, layers);
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let pixels = editor.pixels();
    assert!(editor.execute(set(Some("invalid"))).is_err());
    assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    editor.execute(set(None)).unwrap();
    assert_eq!(editor.pixels().get_pixel(9, 4), &Rgba([0, 0, 0, 0]));
    editor.execute(Request::Undo).unwrap();
    assert_eq!(
        editor.snapshot().document.background.as_deref(),
        Some("#21436580")
    );
    let pixels = editor.pixels();
    editor.execute(set(Some("#21436580"))).unwrap();
    assert!(editor.snapshot().can_redo, "a no-op must not clear redo");
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    editor.execute(Request::Redo).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 17 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document.background, None);
    assert_eq!(reopened.snapshot().document.elements, layers);
    assert_eq!(reopened.pixels(), editor.pixels());
    assert_eq!(fs::read(path).unwrap(), original_file);
}

#[test]
fn image_background_edits_retain_original_assets_and_preserve_redo_on_failure() {
    let (data, id, original) = setup();
    let path = data.path().join("history").join(&id).join("capture.png");
    let original_file = fs::read(&path).unwrap();
    let mut editor = open(data.path(), &id).unwrap();
    let retained_frame = editor.pixels();
    let wand = |x| Request::RemoveImageBackground {
        point: Point { x, y: 1.5 },
        tolerance: 0.,
        contiguous: true,
    };
    let Element::Image(initial) = &editor.snapshot().document.elements[0] else {
        panic!()
    };
    let original_source = initial.src.clone();
    assert!(
        initial.base.locked,
        "the original capture must be editable without unlocking"
    );
    editor.execute(wand(2.5)).unwrap();
    let Element::Image(first) = &editor.snapshot().document.elements[0] else {
        panic!()
    };
    let first_source = first.src.clone();
    assert_ne!(first_source, original_source);
    assert_eq!(
        first.original_src,
        OptionalNullable::Value(original_source.clone())
    );
    assert_eq!(first.base.id, "capture-background");
    assert_eq!(editor.snapshot().document.background, None);
    let mut expected = original.clone();
    expected.put_pixel(2, 1, Rgba([0; 4]));
    assert_eq!(*editor.pixels(), expected);
    editor.execute(wand(3.5)).unwrap();
    editor.execute(Request::Undo).unwrap();
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let pixels = editor.pixels();
    for x in [2.5, 7., f64::NAN] {
        assert!(editor.execute(wand(x)).is_err());
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
        assert!(editor.snapshot().can_redo);
    }
    editor.execute(Request::Redo).unwrap();
    expected.put_pixel(3, 1, Rgba([0; 4]));
    assert_eq!(*editor.pixels(), expected);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 29 })
        .unwrap();
    let mut reopened = open(data.path(), &id).unwrap();
    assert_eq!(*reopened.pixels(), expected);
    reopened.execute(wand(4.5)).unwrap();
    let Element::Image(reopened_image) = &reopened.snapshot().document.elements[0] else {
        panic!()
    };
    assert_eq!(
        reopened_image.original_src,
        OptionalNullable::Value(original_source)
    );
    assert_ne!(reopened_image.src, first_source);
    assert_eq!(
        *retained_frame, original,
        "old UI frames and source bitmaps remain immutable"
    );
    assert_eq!(fs::read(path).unwrap(), original_file);
}

fn background_brush(points: &[(f64, f64)], mode: &str) -> Request {
    serde_json::from_value(json!({
        "operation": "paint_image_background",
        "points": points.iter().map(|(x, y)| json!({"x": x, "y": y})).collect::<Vec<_>>(),
        "size": 2.0,
        "softness": 0.0,
        "mode": mode,
    }))
    .unwrap()
}

#[test]
fn background_brush_previews_preserve_state_and_match_one_committed_stroke() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::SetBackground {
            color: Some("#123456".into()),
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    for mode in ["erase", "restore"] {
        editor
            .execute(Request::SaveDraft { updated_at_ms: 42 })
            .unwrap();
        let before = serde_json::to_value(editor.snapshot()).unwrap();
        let frame = editor.pixels();
        let retained = open(data.path(), &id).unwrap().pixels();
        if mode == "erase" {
            let soft = || {
                serde_json::from_value(json!({
                    "operation": "paint_image_background", "points": [{"x": 2.5, "y": 1.5}],
                    "size": 4, "softness": 100, "mode": "erase"
                }))
                .unwrap()
            };
            let feathered = editor.preview_drawing(soft()).unwrap();
            assert!(feathered.get_pixel(3, 1)[3] > 0 && feathered.get_pixel(3, 1)[3] < 255);
            assert_eq!(
                *feathered,
                *editor.preview_drawing(soft()).unwrap(),
                "repeated previews must not accumulate soft-edge erasure"
            );
        }
        let preview = editor
            .preview_drawing(background_brush(&[(2.5, 1.5)], mode))
            .unwrap();
        assert_eq!(
            preview.get_pixel(2, 1),
            if mode == "erase" {
                &Rgba([0; 4])
            } else {
                original.get_pixel(2, 1)
            }
        );
        assert_eq!(preview.get_pixel(6, 2), original.get_pixel(6, 2));
        // Replaying a complete gesture must start from published pixels, not the previous preview.
        let repeated = editor
            .preview_drawing(background_brush(&[(2.5, 1.5)], mode))
            .unwrap();
        assert_eq!(*preview, *repeated);
        assert!(editor.preview_drawing(background_brush(&[], mode)).is_err());
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(Arc::ptr_eq(&frame, &editor.pixels()));
        assert_eq!(*open(data.path(), &id).unwrap().pixels(), *retained);
        editor
            .execute(background_brush(&[(2.5, 1.5)], mode))
            .unwrap();
        assert_eq!(*preview, *editor.pixels());
        editor.execute(Request::Undo).unwrap();
        assert_eq!(*frame, *editor.pixels());
        editor.execute(Request::Redo).unwrap();
    }
    assert_eq!(*editor.pixels(), original);
}

#[test]
fn background_brush_erases_restores_and_undoes_each_completed_stroke() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::SetBackground {
            color: Some("#123456".into()),
        })
        .unwrap();
    let Element::Image(initial) = &editor.snapshot().document.elements[0] else {
        panic!()
    };
    assert!(initial.base.locked);
    let original_src = initial.src.clone();

    editor
        .execute(background_brush(&[(2.5, 1.5)], "erase"))
        .unwrap();
    assert_eq!(editor.pixels().get_pixel(2, 1), &Rgba([0; 4]));
    let Element::Image(erased) = &editor.snapshot().document.elements[0] else {
        panic!()
    };
    assert_eq!(
        erased.original_src,
        OptionalNullable::Value(original_src.clone())
    );
    assert_eq!(editor.snapshot().document.background, None);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels().get_pixel(2, 1), original.get_pixel(2, 1));
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels().get_pixel(2, 1), &Rgba([0; 4]));

    editor
        .execute(background_brush(&[(2.5, 1.5)], "restore"))
        .unwrap();
    assert_eq!(*editor.pixels(), original);
    let Element::Image(restored) = &editor.snapshot().document.elements[0] else {
        panic!()
    };
    assert_eq!(
        restored.original_src,
        OptionalNullable::Value(original_src.clone())
    );
    editor
        .execute(Request::SaveDraft { updated_at_ms: 31 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    let Element::Image(reopened_image) = &reopened.snapshot().document.elements[0] else {
        panic!()
    };
    assert_eq!(
        reopened_image.original_src,
        OptionalNullable::Value(original_src)
    );
    assert_eq!(reopened.pixels().get_pixel(2, 1), original.get_pixel(2, 1));
}

#[test]
fn background_brush_locks_initial_target_and_failures_and_noops_are_atomic() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(2, 3, Rgba([200, 30, 40, 255])),
            name: "front".into(),
            selected_id: None,
            point: Some(Point { x: 1., y: 1.5 }),
        })
        .unwrap();
    let mut document = editor.snapshot().document.clone();
    let Element::Image(front) = &mut document.elements[1] else {
        panic!()
    };
    front.base.x = 0.;
    front.base.y = 0.;
    front.width = 2.;
    front.height = 3.;
    front.base.locked = true;
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(background_brush(&[(1.5, 1.5), (5.5, 1.5)], "erase"))
        .unwrap();
    assert_eq!(editor.pixels().get_pixel(5, 1)[3], 255);
    assert_eq!(editor.pixels().get_pixel(1, 1)[3], 0);

    editor.execute(Request::Undo).unwrap();
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let frame = editor.pixels();
    for request in [
        background_brush(&[], "erase"),
        background_brush(&[(20., 20.)], "erase"),
        background_brush(&[(1.5, 1.5)], "restore"),
        serde_json::from_value(json!({
            "operation": "paint_image_background", "points": [{"x": 1, "y": 1}],
            "size": 0, "softness": 0, "mode": "erase"
        }))
        .unwrap(),
    ] {
        assert!(editor.execute(request).is_err());
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(Arc::ptr_eq(&frame, &editor.pixels()));
        assert!(editor.snapshot().can_redo);
    }
    editor.execute(Request::Redo).unwrap();
    editor
        .execute(Request::SetBackground {
            color: Some("#123456".into()),
        })
        .unwrap();
    editor
        .execute(Request::SetBackground {
            color: Some("#654321".into()),
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    assert!(editor.snapshot().can_redo);
    let frame = editor.pixels();
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    editor
        .execute(background_brush(&[(1.5, 1.5)], "erase"))
        .unwrap();
    assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
}

#[test]
fn background_brush_scales_radius_in_oriented_natural_pixels_and_keeps_first_target() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    document.width = 9.;
    document.height = 14.;
    let Element::Image(image) = &mut document.elements[0] else {
        panic!()
    };
    image.orientation = Some(ImageOrientation::Rotate90);
    image.width = 9.;
    image.height = 14.;
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(
            serde_json::from_value(json!({
                "operation": "paint_image_background", "mode": "erase", "size": 6, "softness": 0,
                "points": [{"x": 1.5, "y": 5}, {"x": -100, "y": 5}]
            }))
            .unwrap(),
        )
        .unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 37 })
        .unwrap();
    let Element::Image(image) = &editor.snapshot().document.elements[0] else {
        panic!()
    };
    let asset = data
        .path()
        .join("drafts")
        .join(&id)
        .join("assets")
        .join(format!(
            "{}.png",
            image.src.strip_prefix("draft-asset:").unwrap()
        ));
    let actual = image::open(asset).unwrap().to_rgba8();
    // 90° swaps the displayed natural width to 3. A six-document-pixel brush
    // on a nine-pixel-wide layer has radius 1, not 7/3. The seed is (2,2).
    let mut expected = original;
    for (x, y) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
        expected.put_pixel(x, y, Rgba([0; 4]));
    }
    assert_eq!(actual, expected);
}

#[test]
fn wand_picks_front_visible_locked_image_without_modifying_hidden_or_underlying_images() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(7, 3, Rgba([201, 43, 71, 255])),
            name: "Overlay".into(),
            selected_id: None,
            point: Some(Point { x: 3.5, y: 1.5 }),
        })
        .unwrap();
    let mut document = editor.snapshot().document.clone();
    let Element::Image(front) = &mut document.elements[1] else {
        panic!()
    };
    front.base.x = 0.;
    front.base.y = 0.;
    front.base.locked = true;
    front.width = 7.;
    front.height = 3.;
    let source = front.src.clone();
    let mut hidden = front.clone();
    hidden.base.id = "hidden-front".into();
    hidden.base.visible = false;
    document.elements.push(Element::Image(hidden));
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(Request::RemoveImageBackground {
            point: Point { x: 2.5, y: 1.5 },
            tolerance: 0.,
            contiguous: true,
        })
        .unwrap();
    let snapshot = editor.snapshot();
    let Element::Image(front) = &snapshot.document.elements[1] else {
        panic!()
    };
    let Element::Image(hidden) = &snapshot.document.elements[2] else {
        panic!()
    };
    assert_ne!(front.src, source);
    assert_eq!(hidden.src, source);
    assert_eq!(
        *editor.pixels(),
        original,
        "clearing the top visible image reveals the unmodified capture"
    );
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    assert!(
        editor
            .execute(Request::RemoveImageBackground {
                point: Point { x: 2.5, y: 1.5 },
                tolerance: 0.,
                contiguous: true,
            })
            .is_err(),
        "a transparent top image must not expose the underlying image to the wand"
    );
    assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
}

#[test]
fn wand_tolerance_rounds_and_clamps_like_shipping_controls() {
    for (tolerance, cleared) in [(-1., 1), (30.49, 1), (30.5, 2), (256., 21)] {
        let (data, id, _) = setup();
        let mut editor = open(data.path(), &id).unwrap();
        editor
            .execute(Request::RemoveImageBackground {
                point: Point { x: 0., y: 0. },
                tolerance,
                contiguous: true,
            })
            .unwrap();
        assert_eq!(
            editor
                .pixels()
                .pixels()
                .filter(|pixel| pixel[3] == 0)
                .count(),
            cleared
        );
    }
}

#[test]
fn exports_encode_current_pixels_without_mutating_session_or_original_files() {
    use captures_app::editor_session::ExportOptions;

    let (data, id, _) = setup();
    let directory = data.path().join("history").join(&id);
    let original = fs::read(directory.join("capture.png")).unwrap();
    let metadata = fs::read(directory.join("metadata.json")).unwrap();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    document.background = None;
    editor.execute(Request::Commit { document }).unwrap();
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 6.,
            height: 3.,
        })
        .unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 9.,
            height: 5.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    assert!(editor.snapshot().can_undo && editor.snapshot().can_redo);
    assert!(editor.snapshot().unsaved_changes);
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let pixels = editor.pixels();
    let expected = RgbaImage::from_fn(6, 3, |x, y| {
        // Crop translates layers without destroying off-canvas source pixels.
        if x < 5 && y < 2 {
            Rgba([(x + 2) as u8 * 31, (y + 1) as u8 * 71, 19, 255])
        } else {
            Rgba([0, 0, 0, 0])
        }
    });
    for format in ["png", "jpeg", "webp"] {
        let options: ExportOptions = serde_json::from_value(json!({
            "format":format, "quality":"preserve", "quality_value":100, "png":{},
        }))
        .unwrap();
        assert_eq!(options.size, captures_image::ExportSize::Original);
        let resized = editor
            .encode_export(ExportOptions {
                size: captures_image::ExportSize::Custom {
                    width: 3,
                    height: 1,
                },
                ..options
            })
            .unwrap();
        assert_eq!(
            image::load_from_memory(&resized)
                .unwrap()
                .into_rgba8()
                .dimensions(),
            (3, 1)
        );
        let bytes = editor.encode_export(options).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (6, 3));
        if format == "jpeg" {
            assert!(decoded.pixels().all(|pixel| pixel[3] == 255));
            assert!(
                decoded.get_pixel(5, 2).0[..3]
                    .iter()
                    .all(|channel| *channel >= 250)
            );
            assert!(decoded.get_pixel(0, 0)[0] < 100);
        } else {
            assert_eq!(decoded, expected);
        }
        let limited = ExportOptions {
            max_size_bytes: Some(0),
            ..options
        };
        assert!(editor.encode_export(limited).is_err());
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
    }
    assert!(!data.path().join("drafts").exists());
    assert_eq!(fs::read(directory.join("capture.png")).unwrap(), original);
    assert_eq!(fs::read(directory.join("metadata.json")).unwrap(), metadata);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels().dimensions(), (9, 5));
}

#[test]
fn layer_json_commands_render_transactionally_and_restore_shared_assets() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let layer = |id: &str, edit| {
        serde_json::from_value::<Request>(json!({
            "operation": "layer", "id": id, "edit": edit,
        }))
        .unwrap()
    };
    editor
        .execute(layer(
            "capture-background",
            json!({
                "action": "duplicate", "new_id": "copy",
            }),
        ))
        .unwrap();
    editor
        .execute(layer(
            "copy",
            json!({
                "action": "translate", "delta_x": -22, "delta_y": -23,
            }),
        ))
        .unwrap();
    assert_eq!(editor.pixels().get_pixel(3, 1).0, [31, 0, 19, 255]);
    editor
        .execute(layer(
            "copy",
            json!({"action": "visibility", "visible": false}),
        ))
        .unwrap();
    assert_eq!(editor.pixels().as_ref(), &original);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels().get_pixel(3, 1).0, [31, 0, 19, 255]);
    assert!(editor.snapshot().can_redo);
    let frame = editor.pixels();
    // Locked no-ops and invalid edits cannot destroy redo or the retained frame.
    editor
        .execute(layer("capture-background", json!({"action": "delete"})))
        .unwrap();
    assert!(
        editor
            .execute(layer("copy", json!({"action": "opacity", "opacity": 101})))
            .is_err()
    );
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    editor
        .execute(layer("copy", json!({"action": "opacity", "opacity": 50})))
        .unwrap();
    let pixel = editor.pixels().get_pixel(3, 1).0;
    assert!((61..=63).contains(&pixel[0]) && (34..=36).contains(&pixel[1]));
    assert_eq!(&pixel[2..], &[19, 255]);
    assert!(!editor.snapshot().can_redo);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 7 })
        .unwrap();
    let restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, editor.snapshot().document);
    assert_eq!(restored.pixels(), editor.pixels());
    assert_eq!(
        fs::read_dir(data.path().join("drafts").join(&id).join("assets"))
            .unwrap()
            .count(),
        1
    );
    let disk = image::open(data.path().join("history").join(id).join("capture.png"))
        .unwrap()
        .into_rgba8();
    assert_eq!(disk, original);
}

#[test]
fn annotation_control_projection_resolves_defaults_without_authoring_them() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    for (id, shape, width) in [("closed", "rectangle", 10.), ("open", "arrow", 3.)] {
        document.elements.push(
            serde_json::from_value(json!({
                "kind": "shape", "id": id, "shape": shape,
                "x": 0, "y": 0, "endX": 5, "endY": 2, "controls": [],
                "visible": false, "locked": true, "opacity": 100, "blendMode": "source-over",
                "style": {"color": "legacy-color", "strokeWidth": width, "futureStyle": 17}
            }))
            .unwrap(),
        );
    }
    document.elements.push(
        serde_json::from_value(json!({
            "kind": "path", "id": "path", "x": 0, "y": 0,
            "points": [{"x": 0, "y": 0}], "visible": false, "locked": true, "opacity": 100,
            "blendMode": "source-over",
            "style": {"color": "#abcdef", "strokeWidth": 3, "dropShadow": true,
                "dropShadowStyle": {"color": "invalid", "opacity": 130, "blur": -4,
                    "offsetX": -700, "offsetY": 650, "futureShadow": 19}}
        }))
        .unwrap(),
    );
    editor
        .execute(Request::Commit {
            document: document.clone(),
        })
        .unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 8.,
            height: 4.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    let frame = editor.pixels();
    let manifest = data.path().join("drafts").join(&id).join("manifest.json");
    let saved = fs::read(&manifest).unwrap();
    let snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    let controls = &snapshot["annotation_controls"];
    assert_eq!(controls.as_object().unwrap().len(), 3);
    assert!(controls.get("capture-background").is_none());
    assert_eq!(
        controls["closed"],
        json!({
            "closed": true, "color": "legacy-color", "fill": null, "strokeWidth": 10.,
            "strokeEnabled": true, "dropShadow": false,
            "dropShadowStyle": {"color": "#000000", "opacity": 45., "blur": 8.5,
                "offsetX": 0., "offsetY": 3.}
        })
    );
    assert_eq!(controls["open"]["closed"], false);
    assert_eq!(controls["open"]["dropShadowStyle"]["blur"], 6.);
    assert_eq!(controls["open"]["dropShadowStyle"]["offsetY"], 2.);
    assert_eq!(controls["path"]["closed"], false);
    assert_eq!(controls["path"]["dropShadow"], true);
    assert_eq!(
        controls["path"]["dropShadowStyle"],
        json!({
            "color": "#000000", "opacity": 100., "blur": 0.,
            "offsetX": -500., "offsetY": 500., "futureShadow": 19
        })
    );
    assert_eq!(editor.snapshot().document, &document);
    assert!(!editor.snapshot().unsaved_changes);
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    assert_eq!(fs::read(manifest).unwrap(), saved);
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, &document);
    assert_eq!(
        serde_json::to_value(reopened.snapshot()).unwrap()["annotation_controls"],
        *controls
    );
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels().dimensions(), (8, 4));
}

#[test]
fn annotation_style_json_patches_locked_hidden_layers_and_preserves_history_and_drafts() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut baseline = editor.snapshot().document.clone();
    baseline.width = 32.;
    baseline.height = 24.;
    baseline.background = None;
    baseline
        .extra
        .insert("futureDocument".into(), json!({"keep": "annotation-style"}));
    let Element::Image(background) = &mut baseline.elements[0] else {
        panic!()
    };
    background.base.visible = false;
    background
        .extra
        .insert("futureImage".into(), json!({"keep": true}));
    baseline.elements.extend([
        serde_json::from_value(json!({
            "kind": "shape",
            "id": "locked-shape",
            "x": 5,
            "y": 7,
            "endX": 15,
            "endY": 17,
            "controls": [],
            "shape": "rectangle",
            "locked": true,
            "visible": true,
            "opacity": 100,
            "blendMode": "source-over",
            "style": {
                "color": "#111111",
                "fill": "#cc2233",
                "strokeWidth": 4,
                "strokeEnabled": true,
                "dropShadow": false,
                "dropShadowStyle": {
                    "color": "#334455",
                    "opacity": 70,
                    "blur": 2,
                    "offsetX": 1,
                    "offsetY": -3,
                    "futureShadow": {"keep": [3, 1]}
                },
                "futureStyle": {"keep": 9}
            },
            "futureShape": ["preserve"]
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "kind": "path",
            "id": "hidden-path",
            "x": 3,
            "y": 20,
            "points": [{"x": 3, "y": 20}, {"x": 23, "y": 20}],
            "locked": true,
            "visible": false,
            "opacity": 100,
            "blendMode": "source-over",
            "style": {
                "color": "#0000ff",
                "fill": "#abcdef",
                "strokeWidth": 3,
                "strokeEnabled": false,
                "dropShadow": false,
                "futurePathStyle": "keep"
            },
            "futurePath": {"keep": true}
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "kind": "text",
            "id": "hidden-text",
            "x": 1,
            "y": 1,
            "locked": true,
            "visible": false,
            "opacity": 100,
            "blendMode": "source-over",
            "text": "unsupported target",
            "fontSize": 14,
            "width": 80,
            "fontFamily": "Inter",
            "bold": false,
            "italic": false,
            "align": "left",
            "color": "#ffffff",
            "background": null,
            "outlined": false,
            "roundedBackground": false,
            "futureText": "keep"
        }))
        .unwrap(),
    ]);
    editor
        .execute(Request::Commit { document: baseline })
        .unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    drop(editor);

    let mut editor = open(data.path(), &id).unwrap();
    let layer = |id: &str, edit| {
        serde_json::from_value::<Request>(json!({
            "operation": "layer", "id": id, "edit": edit,
        }))
        .unwrap()
    };
    editor
        .execute(layer(
            "locked-shape",
            json!({
                "action": "annotation_style",
                "patch": {
                    "color": "#123456",
                    "fill": "#e04090",
                    "strokeWidth": 8,
                    "strokeEnabled": false,
                    "dropShadowStyle": {
                        "color": "#20c060",
                        "opacity": 80,
                        "blur": 0,
                        "offsetX": 6
                    }
                }
            }),
        ))
        .unwrap();
    let enabled = editor.snapshot().document.clone();
    let Element::Shape(shape) = &enabled.elements[1] else {
        panic!()
    };
    assert!(shape.base.locked);
    assert_eq!(shape.style.color, "#123456");
    assert_eq!(shape.style.fill.as_deref(), Some("#e04090"));
    assert_eq!(shape.style.stroke_width, 8.);
    assert_eq!(shape.style.stroke_enabled, Some(false));
    assert_eq!(shape.style.drop_shadow, Some(true));
    assert_eq!(shape.style.extra["futureStyle"], json!({"keep": 9}));
    let shadow = shape.style.drop_shadow_style.as_ref().unwrap();
    assert_eq!(shadow.color, "#20c060");
    assert_eq!((shadow.opacity, shadow.blur), (80., 0.));
    assert_eq!((shadow.offset_x, shadow.offset_y), (6., -3.));
    assert_eq!(shadow.extra["futureShadow"], json!({"keep": [3, 1]}));
    assert_eq!(shape.extra["futureShape"], json!(["preserve"]));
    assert_eq!(editor.pixels().get_pixel(10, 12).0, [224, 64, 144, 255]);
    let shadow_pixel = editor.pixels().get_pixel(18, 9).0;
    for (actual, expected) in shadow_pixel[..3].iter().zip([32_u8, 192, 96]) {
        assert!(actual.abs_diff(expected) <= 1, "{shadow_pixel:?}");
    }
    assert_eq!(shadow_pixel[3], 204);

    editor
        .execute(layer(
            "locked-shape",
            json!({
                "action": "annotation_style",
                "patch": {"dropShadow": false}
            }),
        ))
        .unwrap();
    let Element::Shape(disabled) = &editor.snapshot().document.elements[1] else {
        panic!()
    };
    assert_eq!(disabled.style.drop_shadow, Some(false));
    assert_eq!(disabled.style.drop_shadow_style.as_ref(), Some(shadow));
    assert_eq!(editor.pixels().get_pixel(18, 9).0, [0, 0, 0, 0]);

    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &enabled);
    assert!(editor.snapshot().can_redo);
    let retained_frame = editor.pixels();
    let retained_snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    let manifest_path = data.path().join("drafts").join(&id).join("manifest.json");
    let retained_manifest = fs::read(&manifest_path).unwrap();
    for request in [
        layer(
            "capture-background",
            json!({
                "action": "annotation_style",
                "patch": {"color": "#ffffff"}
            }),
        ),
        layer(
            "hidden-text",
            json!({
                "action": "annotation_style",
                "patch": {"strokeWidth": 12}
            }),
        ),
        layer(
            "locked-shape",
            json!({"action": "annotation_style", "patch": {}}),
        ),
        layer(
            "locked-shape",
            json!({
                "action": "annotation_style",
                "patch": {"dropShadowStyle": {}}
            }),
        ),
    ] {
        editor.execute(request).unwrap();
        assert_eq!(
            serde_json::to_value(editor.snapshot()).unwrap(),
            retained_snapshot
        );
        assert!(Arc::ptr_eq(&retained_frame, &editor.pixels()));
        assert!(editor.snapshot().can_redo);
        assert_eq!(fs::read(&manifest_path).unwrap(), retained_manifest);
    }
    assert!(
        editor
            .execute(layer(
                "missing",
                json!({
                    "action": "annotation_style",
                    "patch": {"color": "#ffffff"}
                }),
            ))
            .is_err()
    );
    assert!(
        editor
            .execute(layer(
                "locked-shape",
                json!({
                    "action": "annotation_style",
                    "patch": {"fill": "invalid-color"}
                }),
            ))
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(editor.snapshot()).unwrap(),
        retained_snapshot
    );
    assert!(Arc::ptr_eq(&retained_frame, &editor.pixels()));
    assert!(editor.snapshot().can_redo);
    for stroke_width in [f64::NAN, f64::INFINITY] {
        assert!(
            editor
                .execute(Request::Layer {
                    id: "hidden-path".into(),
                    edit: LayerEdit::AnnotationStyle {
                        patch: AnnotationStylePatch {
                            stroke_width: Some(stroke_width),
                            ..Default::default()
                        },
                    },
                })
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(editor.snapshot()).unwrap(),
            retained_snapshot
        );
        assert!(Arc::ptr_eq(&retained_frame, &editor.pixels()));
        assert!(editor.snapshot().can_redo);
        assert_eq!(fs::read(&manifest_path).unwrap(), retained_manifest);
    }

    editor.execute(Request::Redo).unwrap();
    editor
        .execute(layer(
            "locked-shape",
            json!({
                "action": "annotation_style",
                "patch": {"dropShadowStyle": {"offsetX": 7}}
            }),
        ))
        .unwrap();
    let Element::Shape(shape) = &editor.snapshot().document.elements[1] else {
        panic!()
    };
    let shadow = shape.style.drop_shadow_style.as_ref().unwrap();
    assert_eq!(shape.style.drop_shadow, Some(true));
    assert_eq!((shadow.offset_x, shadow.offset_y), (7., -3.));
    assert_eq!(shadow.color, "#20c060");
    assert_eq!(shadow.extra["futureShadow"], json!({"keep": [3, 1]}));

    editor
        .execute(layer(
            "hidden-path",
            json!({
                "action": "annotation_style",
                "patch": {
                    "color": "#ffaa00",
                    "fill": null,
                    "strokeWidth": 5,
                    "strokeEnabled": true,
                    "dropShadowStyle": {"offsetY": 4}
                }
            }),
        ))
        .unwrap();
    let Element::Path(path) = &editor.snapshot().document.elements[2] else {
        panic!()
    };
    assert!(path.base.locked && !path.base.visible);
    assert_eq!(path.style.color, "#ffaa00");
    assert_eq!(path.style.stroke_width, 5.);
    assert_eq!(path.style.fill.as_deref(), Some("#abcdef"));
    assert_eq!(path.style.stroke_enabled, Some(false));
    assert_eq!(path.style.drop_shadow, Some(true));
    let path_shadow = path.style.drop_shadow_style.as_ref().unwrap();
    assert_eq!(path_shadow.color, "#000000");
    assert_eq!((path_shadow.opacity, path_shadow.blur), (45., 6.));
    assert_eq!((path_shadow.offset_x, path_shadow.offset_y), (0., 4.));
    assert_eq!(path.style.extra["futurePathStyle"], "keep");
    assert_eq!(path.extra["futurePath"], json!({"keep": true}));

    editor
        .execute(layer(
            "hidden-path",
            json!({"action": "visibility", "visible": true}),
        ))
        .unwrap();
    let path_pixel = editor.pixels().get_pixel(12, 20).0;
    assert!(path_pixel[0] >= 250 && path_pixel[1] >= 165 && path_pixel[2] <= 5);
    let final_document = editor.snapshot().document.clone();
    let final_pixels = editor.pixels();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 2 })
        .unwrap();
    drop(editor);

    let restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &final_document);
    assert_eq!(restored.pixels(), final_pixels);
    assert_eq!(
        restored.snapshot().document.extra["futureDocument"],
        json!({"keep": "annotation-style"})
    );
}

#[test]
fn image_transform_json_preserves_center_pixels_history_and_draft_data() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(image_transform("capture-background", "rotate-clockwise"))
        .unwrap();
    assert_eq!(editor.pixels().dimensions(), (3, 7));
    assert_eq!(
        (
            editor.snapshot().document.width,
            editor.snapshot().document.height
        ),
        (3., 7.)
    );
    for y in 0..7 {
        for x in 0..3 {
            assert_eq!(
                editor.pixels().get_pixel(x, y),
                original.get_pixel(y, 2 - x),
                "fresh-photo pixel ({x}, {y})"
            );
        }
    }
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels().as_ref(), &original);

    let mut document = editor.snapshot().document.clone();
    document.width = 11.;
    document.height = 11.;
    document.background = None;
    document
        .extra
        .insert("futureDocument".into(), json!({"keep": [3, 1]}));
    let Element::Image(image) = &mut document.elements[0] else {
        panic!()
    };
    image.base.x = 2.;
    image.base.y = 4.;
    image
        .extra
        .insert("futureImage".into(), json!({"keep": true}));
    document.elements.push(
        serde_json::from_value(json!({
            "kind": "text",
            "id": "locked-note",
            "x": -3.5,
            "y": 8.25,
            "locked": true,
            "visible": false,
            "opacity": 100,
            "blendMode": "source-over",
            "text": "future note",
            "fontSize": 17,
            "width": 91,
            "fontFamily": "Inter",
            "bold": false,
            "italic": false,
            "align": "left",
            "color": "#123456",
            "background": null,
            "outlined": false,
            "roundedBackground": false,
            "futureText": {"keep": "too"}
        }))
        .unwrap(),
    );
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    drop(editor);

    // Reopening makes the prepared asymmetric document the persisted baseline,
    // so history assertions below measure only layer-transform commands.
    let mut editor = open(data.path(), &id).unwrap();
    let baseline = editor.snapshot().document.clone();
    assert!(!editor.snapshot().can_undo);

    // Shipping permits transforms on the locked capture background.
    editor
        .execute(image_transform("capture-background", "rotate-clockwise"))
        .unwrap();
    let rotated = editor.snapshot().document.clone();
    let Element::Image(image) = &rotated.elements[0] else {
        panic!()
    };
    assert!(image.base.locked);
    assert_eq!(image.orientation, Some(ImageOrientation::Rotate90));
    assert_eq!((image.base.x, image.base.y), (4., 2.));
    assert_eq!((image.width, image.height), (3., 7.));
    assert_eq!(
        (
            image.base.x + image.width / 2.,
            image.base.y + image.height / 2.
        ),
        (5.5, 5.5)
    );
    assert_eq!(image.extra["futureImage"], json!({"keep": true}));
    assert_eq!(rotated.extra["futureDocument"], json!({"keep": [3, 1]}));
    assert_eq!(rotated.elements[1], baseline.elements[1]);
    let pixels = editor.pixels();
    assert_eq!(pixels.get_pixel(3, 2).0, [0, 0, 0, 0]);
    for y in 0..7 {
        for x in 0..3 {
            assert_eq!(
                pixels.get_pixel(x + 4, y + 2),
                original.get_pixel(y, 2 - x),
                "rotated pixel ({x}, {y})"
            );
        }
    }

    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &baseline);
    assert!(editor.snapshot().can_redo);
    let baseline_frame = editor.pixels();
    // Shipping ignores image-transform actions for non-image layers. The exact
    // no-op and a rejected missing-layer command must retain redo and its frame.
    editor
        .execute(image_transform("locked-note", "flip-horizontal"))
        .unwrap();
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&baseline_frame, &editor.pixels()));
    assert!(
        editor
            .execute(image_transform("missing-layer", "flip-horizontal"))
            .is_err()
    );
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&baseline_frame, &editor.pixels()));

    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &rotated);
    assert_eq!(editor.pixels(), pixels);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 2 })
        .unwrap();
    drop(editor);

    let mut restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &rotated);
    assert_eq!(restored.pixels(), pixels);
    assert_eq!(
        restored.snapshot().document.extra["futureDocument"],
        json!({"keep": [3, 1]})
    );
    // Hidden image layers remain transformable, but continue contributing no
    // pixels. Left-composition turns flip-horizontal × rotate-90 into transpose.
    restored
        .execute(
            serde_json::from_value(json!({
                "operation": "layer",
                "id": "capture-background",
                "edit": {"action": "visibility", "visible": false},
            }))
            .unwrap(),
        )
        .unwrap();
    restored
        .execute(image_transform("capture-background", "flip-horizontal"))
        .unwrap();
    let Element::Image(hidden) = &restored.snapshot().document.elements[0] else {
        panic!()
    };
    assert_eq!(hidden.orientation, Some(ImageOrientation::Transpose));
    assert!(
        restored
            .pixels()
            .pixels()
            .all(|pixel| pixel.0 == [0, 0, 0, 0])
    );
}

#[test]
fn closed_shape_json_creation_renders_and_rolls_back_history_before_draft_reopen() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    document.width = 12.;
    document.height = 8.;
    document.background = None;
    document
        .extra
        .insert("futureDocument".into(), json!({"keep": "shape-create"}));
    let Element::Image(image) = &mut document.elements[0] else {
        panic!()
    };
    image
        .extra
        .insert("futureImage".into(), json!({"keep": [7, 3]}));
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    drop(editor);

    // Reopen so creation is one transaction on top of a persisted baseline.
    let mut editor = open(data.path(), &id).unwrap();
    let baseline = editor.snapshot().document.clone();
    let baseline_frame = editor.pixels();
    let rectangle: Request = serde_json::from_value(json!({
        "operation": "create_closed_shape",
        "shape": "rectangle",
        "start": {"x": 1.25, "y": 1.25},
        "end": {"x": 5.75, "y": 5.75}
    }))
    .unwrap();
    editor.execute(rectangle).unwrap();
    let rectangle_document = editor.snapshot().document.clone();
    let Element::Shape(rectangle) = rectangle_document.elements.last().unwrap() else {
        panic!()
    };
    assert!(!rectangle.base.id.is_empty());
    assert_ne!(rectangle.base.id, "capture-background");
    assert_eq!(rectangle.shape, "rectangle");
    assert_eq!((rectangle.base.x, rectangle.base.y), (1.25, 1.25));
    assert_eq!((rectangle.end_x, rectangle.end_y), (5.75, 5.75));
    assert!(!rectangle.base.locked && rectangle.base.visible);
    assert_eq!(rectangle.base.opacity, 100.);
    assert_eq!(rectangle.base.blend_mode, "source-over");
    assert_eq!(rectangle.style.color, "#ff3b5c");
    assert_eq!(rectangle.style.fill.as_deref(), Some("#ff3b5c"));
    assert_eq!(rectangle.style.stroke_width, 8.);
    assert_eq!(rectangle.style.stroke_enabled, Some(false));
    assert_eq!(rectangle.style.drop_shadow, Some(false));
    assert_eq!(editor.pixels().get_pixel(3, 3).0, [255, 59, 92, 255]);
    assert_eq!(editor.pixels().get_pixel(10, 7).0, [0, 0, 0, 0]);

    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &baseline);
    assert_eq!(editor.pixels(), baseline_frame);
    assert!(editor.snapshot().can_redo);
    let before_failure = serde_json::to_value(editor.snapshot()).unwrap();
    let retained_frame = editor.pixels();
    let degenerate: Request = serde_json::from_value(json!({
        "operation": "create_closed_shape",
        "shape": "rectangle",
        "start": {"x": 4, "y": 2},
        "end": {"x": 4, "y": 6}
    }))
    .unwrap();
    assert!(editor.execute(degenerate).is_err());
    assert_eq!(
        serde_json::to_value(editor.snapshot()).unwrap(),
        before_failure
    );
    assert!(Arc::ptr_eq(&retained_frame, &editor.pixels()));
    assert!(editor.snapshot().can_redo);
    let invalid_fill: Request = serde_json::from_value(json!({
        "operation": "create_closed_shape",
        "shape": "ellipse",
        "start": {"x": 7, "y": 1},
        "end": {"x": 11, "y": 6},
        "style": {
            "color": "#00ff00",
            "fill": "not-a-color",
            "strokeWidth": 3,
            "strokeEnabled": false,
            "dropShadow": false
        }
    }))
    .unwrap();
    assert!(editor.execute(invalid_fill).is_err());
    assert_eq!(
        serde_json::to_value(editor.snapshot()).unwrap(),
        before_failure
    );
    assert!(Arc::ptr_eq(&retained_frame, &editor.pixels()));
    assert!(editor.snapshot().can_redo);

    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &rectangle_document);
    // A custom ellipse fully outside the negative edges grows the canvas and
    // translates every existing layer before rendering the new pixels.
    let ellipse: Request = serde_json::from_value(json!({
        "operation": "create_closed_shape",
        "shape": "ellipse",
        "start": {"x": -20, "y": -15},
        "end": {"x": -16, "y": -11},
        "style": {
            "color": "#00ff00",
            "fill": "#00ff00",
            "strokeWidth": 3,
            "strokeEnabled": false,
            "dropShadow": false,
            "futureStyle": {"keep": true}
        },
        "opacity": 100
    }))
    .unwrap();
    editor.execute(ellipse).unwrap();
    let final_document = editor.snapshot().document.clone();
    assert_eq!((final_document.width, final_document.height), (35., 26.));
    assert_eq!(
        (
            final_document.elements[0].base().x,
            final_document.elements[0].base().y
        ),
        (23., 18.)
    );
    let Element::Shape(ellipse) = final_document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(ellipse.shape, "ellipse");
    assert_eq!((ellipse.base.x, ellipse.base.y), (3., 3.));
    assert_eq!((ellipse.end_x, ellipse.end_y), (7., 7.));
    assert_eq!(ellipse.style.extra["futureStyle"], json!({"keep": true}));
    assert_eq!(editor.pixels().get_pixel(5, 5).0, [0, 255, 0, 255]);
    assert_eq!(editor.pixels().get_pixel(23, 18), original.get_pixel(0, 0));
    assert_eq!(
        final_document.extra["futureDocument"],
        json!({"keep": "shape-create"})
    );
    let Element::Image(image) = &final_document.elements[0] else {
        panic!()
    };
    assert_eq!(image.extra["futureImage"], json!({"keep": [7, 3]}));

    editor
        .execute(Request::SaveDraft { updated_at_ms: 2 })
        .unwrap();
    let final_pixels = editor.pixels();
    drop(editor);
    let restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &final_document);
    assert_eq!(restored.pixels(), final_pixels);
}

#[test]
fn polygon_creation_selectable_bounds_failure_undo_and_draft_restore() {
    for shape in ["triangle", "diamond", "star"] {
        let (data, id, _) = setup();
        let mut editor = open(data.path(), &id).unwrap();
        let mut document = editor.snapshot().document.clone();
        document.width = 100.;
        document.height = 80.;
        document.background = None;
        let Element::Image(background) = &mut document.elements[0] else {
            panic!()
        };
        background.base.visible = false;
        editor.execute(Request::Commit { document }).unwrap();
        let baseline = editor.snapshot().document.clone();
        editor
            .execute(
                serde_json::from_value(json!({
                    "operation": "create_closed_shape", "shape": shape,
                    "start": {"x": 90, "y": 70}, "end": {"x": 10, "y": 20}
                }))
                .unwrap(),
            )
            .unwrap();
        let created = editor.snapshot().document.clone();
        let element = created.elements.last().unwrap();
        assert_eq!(serde_json::to_value(element).unwrap()["shape"], shape);
        assert!(!element.base().id.is_empty());
        let bounds = element.selection_bounds().unwrap();
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (5., 15., 90., 60.)
        );
        let pixels = editor.pixels();
        assert_eq!(pixels.get_pixel(50, 45).0, [255, 59, 92, 255]);
        assert_eq!(pixels.get_pixel(12, 22).0, [0, 0, 0, 0]);
        editor.execute(Request::Undo).unwrap();
        assert_eq!(editor.snapshot().document, &baseline);
        let before_failure = serde_json::to_value(editor.snapshot()).unwrap();
        let retained = editor.pixels();
        for end in [json!({"x": 10, "y": 70}), json!({"x": 90, "y": 20})] {
            assert!(
                editor
                    .execute(
                        serde_json::from_value(json!({
                            "operation": "create_closed_shape", "shape": shape,
                            "start": {"x": 10, "y": 20}, "end": end
                        }))
                        .unwrap()
                    )
                    .is_err()
            );
            assert_eq!(
                serde_json::to_value(editor.snapshot()).unwrap(),
                before_failure
            );
            assert!(Arc::ptr_eq(&retained, &editor.pixels()));
        }
        editor.execute(Request::Redo).unwrap();
        assert_eq!(editor.snapshot().document, &created);
        assert_eq!(editor.pixels(), pixels);
        editor
            .execute(Request::SaveDraft { updated_at_ms: 2 })
            .unwrap();
        drop(editor);
        let restored = open(data.path(), &id).unwrap();
        assert_eq!(restored.snapshot().document, &created);
        assert_eq!(restored.pixels(), pixels);
    }
}

#[test]
fn open_shape_json_creation_renders_expands_and_restores_draft_history() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    document.width = 40.;
    document.height = 30.;
    document.background = None;
    document
        .extra
        .insert("futureDocument".into(), json!({"keep": "open-create"}));
    let Element::Image(background) = &mut document.elements[0] else {
        panic!()
    };
    background.base.visible = false;
    background
        .extra
        .insert("futureImage".into(), json!({"keep": [4, 9]}));
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    let manifest_path = data.path().join("drafts").join(&id).join("manifest.json");
    let baseline_manifest = fs::read(&manifest_path).unwrap();
    let baseline = editor.snapshot().document.clone();

    // Shipping keeps even a click-only line: round caps render it as a dot.
    let dot: Request = serde_json::from_value(json!({
        "operation": "create_open_shape",
        "shape": "line",
        "start": {"x": 5.25, "y": 4.75},
        "end": {"x": 5.25, "y": 4.75}
    }))
    .unwrap();
    editor.execute(dot).unwrap();
    let line_document = editor.snapshot().document.clone();
    let Element::Shape(line) = line_document.elements.last().unwrap() else {
        panic!()
    };
    assert!(!line.base.id.is_empty());
    assert_eq!(line.shape, "line");
    assert_eq!((line.base.x, line.base.y), (5.25, 4.75));
    assert_eq!((line.end_x, line.end_y), (5.25, 4.75));
    assert!(line.controls.is_empty());
    assert_eq!(line.style.fill, None);
    assert!(!line.base.locked && line.base.visible);
    assert_eq!(line.base.opacity, 100.);
    assert_eq!(line.base.blend_mode, "source-over");
    assert_eq!(editor.pixels().get_pixel(5, 5).0, [255, 59, 92, 255]);

    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &baseline);
    assert!(editor.snapshot().can_redo);
    let before_failure = serde_json::to_value(editor.snapshot()).unwrap();
    let retained_frame = editor.pixels();
    let short_arrow: Request = serde_json::from_value(json!({
        "operation": "create_open_shape",
        "shape": "arrow",
        "start": {"x": 7.25, "y": 9.5},
        "end": {"x": 8.749, "y": 9.5}
    }))
    .unwrap();
    assert!(editor.execute(short_arrow).is_err());
    let invalid_color: Request = serde_json::from_value(json!({
        "operation": "create_open_shape",
        "shape": "line",
        "start": {"x": 2, "y": 2},
        "end": {"x": 9, "y": 6},
        "style": {
            "color": "not-a-color",
            "fill": "#00ff00",
            "strokeWidth": 4,
            "strokeEnabled": true,
            "dropShadow": false
        }
    }))
    .unwrap();
    assert!(editor.execute(invalid_color).is_err());
    assert_eq!(
        serde_json::to_value(editor.snapshot()).unwrap(),
        before_failure
    );
    assert!(Arc::ptr_eq(&retained_frame, &editor.pixels()));
    assert!(editor.snapshot().can_redo);
    assert_eq!(fs::read(&manifest_path).unwrap(), baseline_manifest);

    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &line_document);
    let outside_arrow: Request = serde_json::from_value(json!({
        "operation": "create_open_shape",
        "shape": "arrow",
        "start": {"x": -55.5, "y": -38.25},
        "end": {"x": -39.25, "y": -29.75},
        "style": {
            "color": "#2277dd",
            "fill": "#00ff00",
            "strokeWidth": 6,
            "strokeEnabled": true,
            "dropShadow": true,
            "dropShadowStyle": {
                "color": "#112233",
                "opacity": 80,
                "blur": 4,
                "offsetX": 9,
                "offsetY": -2
            },
            "futureStyle": {"preserve": "open"}
        },
        "opacity": 62.5
    }))
    .unwrap();
    editor.execute(outside_arrow).unwrap();
    let final_document = editor.snapshot().document.clone();
    assert_eq!((final_document.width, final_document.height), (114., 87.));
    assert_eq!(
        (
            final_document.elements[0].base().x,
            final_document.elements[0].base().y
        ),
        (74., 57.)
    );
    let Element::Shape(translated_line) = &final_document.elements[1] else {
        panic!()
    };
    assert_eq!(
        (translated_line.base.x, translated_line.base.y),
        (79.25, 61.75)
    );
    let Element::Shape(arrow) = final_document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(arrow.shape, "arrow");
    assert_eq!((arrow.base.x, arrow.base.y), (18.5, 18.75));
    assert_eq!((arrow.end_x, arrow.end_y), (34.75, 27.25));
    assert_eq!(arrow.style.fill, None);
    assert_eq!(
        arrow.style.extra["futureStyle"],
        json!({"preserve": "open"})
    );
    assert!(
        editor
            .pixels()
            .pixels()
            .any(|pixel| pixel.0 == [34, 119, 221, 219])
    );
    assert!(
        editor
            .pixels()
            .pixels()
            .any(|pixel| pixel[3] > 0 && pixel[3] < 159)
    );
    assert_eq!(
        final_document.extra["futureDocument"],
        json!({"keep": "open-create"})
    );
    let Element::Image(background) = &final_document.elements[0] else {
        panic!()
    };
    assert_eq!(background.extra["futureImage"], json!({"keep": [4, 9]}));

    let final_pixels = editor.pixels();
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &line_document);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &final_document);
    assert_eq!(editor.pixels(), final_pixels);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 2 })
        .unwrap();
    drop(editor);
    let restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &final_document);
    assert_eq!(restored.pixels(), final_pixels);
}

#[test]
fn freehand_json_creation_renders_expands_and_restores_draft_history() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    document.width = 40.;
    document.height = 30.;
    document.background = None;
    document
        .extra
        .insert("futureDocument".into(), json!({"keep": "freehand-create"}));
    let Element::Image(background) = &mut document.elements[0] else {
        panic!()
    };
    background.base.visible = false;
    background
        .extra
        .insert("futureImage".into(), json!({"keep": [5, 2]}));
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    let manifest_path = data.path().join("drafts").join(&id).join("manifest.json");
    let baseline_manifest = fs::read(&manifest_path).unwrap();
    let baseline = editor.snapshot().document.clone();

    let dot: Request = serde_json::from_value(json!({
        "operation": "create_freehand_path",
        "points": [{"x": 5.25, "y": 4.75}]
    }))
    .unwrap();
    editor.execute(dot).unwrap();
    let dot_document = editor.snapshot().document.clone();
    let Element::Path(path) = dot_document.elements.last().unwrap() else {
        panic!()
    };
    assert!(!path.base.id.is_empty());
    assert_eq!((path.base.x, path.base.y), (5.25, 4.75));
    assert_eq!(path.points, vec![Point { x: 5.25, y: 4.75 }]);
    assert_eq!(path.style.fill, None);
    assert!(!path.base.locked && path.base.visible);
    assert_eq!(path.base.opacity, 100.);
    assert_eq!(path.base.blend_mode, "source-over");
    assert_eq!(editor.pixels().get_pixel(5, 5).0, [255, 59, 92, 255]);

    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &baseline);
    assert!(editor.snapshot().can_redo);
    let before_failure = serde_json::to_value(editor.snapshot()).unwrap();
    let retained_frame = editor.pixels();
    for invalid in [
        json!({"operation": "create_freehand_path", "points": []}),
        json!({
            "operation": "create_freehand_path",
            "points": [{"x": 2, "y": 2}],
            "style": {
                "color": "not-a-color",
                "fill": null,
                "strokeWidth": 4,
                "strokeEnabled": true,
                "dropShadow": false
            }
        }),
    ] {
        let request: Request = serde_json::from_value(invalid).unwrap();
        assert!(editor.execute(request).is_err());
    }
    assert_eq!(
        serde_json::to_value(editor.snapshot()).unwrap(),
        before_failure
    );
    assert!(Arc::ptr_eq(&retained_frame, &editor.pixels()));
    assert!(editor.snapshot().can_redo);
    assert_eq!(fs::read(&manifest_path).unwrap(), baseline_manifest);

    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &dot_document);
    let outside: Request = serde_json::from_value(json!({
        "operation": "create_freehand_path",
        "points": [
            {"x": -58.5, "y": -39.25},
            {"x": -48.75, "y": -32.5},
            {"x": -48.75, "y": -32.5},
            {"x": -42.125, "y": -36.75}
        ],
        "style": {
            "color": "#2277dd",
            "fill": "#00ff00",
            "strokeWidth": 3.5,
            "strokeEnabled": true,
            "dropShadow": true,
            "dropShadowStyle": {
                "color": "#112233",
                "opacity": 80,
                "blur": 4,
                "offsetX": 9,
                "offsetY": -2
            },
            "futureStyle": {"preserve": "freehand"}
        },
        "opacity": 62.5
    }))
    .unwrap();
    editor.execute(outside).unwrap();
    let final_document = editor.snapshot().document.clone();
    assert_eq!((final_document.width, final_document.height), (120., 91.));
    assert_eq!(
        (
            final_document.elements[0].base().x,
            final_document.elements[0].base().y
        ),
        (80., 61.)
    );
    let Element::Path(translated_dot) = &final_document.elements[1] else {
        panic!()
    };
    assert_eq!(
        (translated_dot.base.x, translated_dot.base.y),
        (85.25, 65.75)
    );
    assert_eq!(translated_dot.points, vec![Point { x: 85.25, y: 65.75 }]);
    let Element::Path(path) = final_document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!((path.base.x, path.base.y), (21.5, 21.75));
    assert_eq!(
        path.points,
        vec![
            Point { x: 21.5, y: 21.75 },
            Point { x: 31.25, y: 28.5 },
            Point { x: 31.25, y: 28.5 },
            Point {
                x: 37.875,
                y: 24.25
            },
        ]
    );
    assert_eq!(path.style.fill, None);
    assert_eq!(
        path.style.extra["futureStyle"],
        json!({"preserve": "freehand"})
    );
    assert!(
        editor
            .pixels()
            .pixels()
            .any(|pixel| { pixel[0] == 34 && pixel[1] == 119 && pixel[2] == 221 && pixel[3] > 0 })
    );
    assert!(
        editor
            .pixels()
            .pixels()
            .any(|pixel| { pixel[0] == 17 && pixel[1] == 34 && pixel[2] == 51 && pixel[3] > 0 })
    );
    assert_eq!(
        final_document.extra["futureDocument"],
        json!({"keep": "freehand-create"})
    );
    let Element::Image(background) = &final_document.elements[0] else {
        panic!()
    };
    assert_eq!(background.extra["futureImage"], json!({"keep": [5, 2]}));

    let final_pixels = editor.pixels();
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &dot_document);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &final_document);
    assert_eq!(editor.pixels(), final_pixels);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 2 })
        .unwrap();
    drop(editor);
    let restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &final_document);
    assert_eq!(restored.pixels(), final_pixels);
}

#[test]
fn image_import_is_atomic_undoable_and_draft_owned() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut baseline = editor.snapshot().document.clone();
    baseline
        .extra
        .insert("futureDocument".into(), json!({"keep": [9, 2]}));
    let Element::Image(background) = &mut baseline.elements[0] else {
        panic!()
    };
    background
        .extra
        .insert("futureImage".into(), json!({"keep": true}));
    editor
        .execute(Request::Commit {
            document: baseline.clone(),
        })
        .unwrap();

    let imported = RgbaImage::from_fn(3, 2, |x, y| {
        Rgba([181 + x as u8 * 19, 23 + y as u8 * 61, 97, 255])
    });
    let layer_id = editor
        .import_image(ImportImage {
            pixels: imported.clone(),
            name: "asymmetric.png".into(),
            selected_id: Some("capture-background".into()),
            point: None,
        })
        .unwrap();
    let imported_document = editor.snapshot().document.clone();
    assert_eq!(
        (imported_document.width, imported_document.height),
        (7., 5.)
    );
    assert_eq!(imported_document.extra, baseline.extra);
    assert_eq!(imported_document.elements.len(), 2);
    let Element::Image(layer) = &imported_document.elements[1] else {
        panic!()
    };
    assert_eq!(layer.base.id, layer_id);
    assert_eq!((layer.base.x, layer.base.y), (2., 3.));
    assert_eq!((layer.width, layer.height), (3., 2.));
    assert_eq!((layer.natural_width, layer.natural_height), (3., 2.));
    assert!(!layer.base.locked && layer.base.visible);
    assert_eq!(layer.base.opacity, 100.);
    assert_eq!(layer.base.blend_mode, "source-over");
    assert_eq!(layer.source, "imported");
    assert!(layer.src.starts_with("draft-asset:"));
    assert!(matches!(layer.original_src, OptionalNullable::Null));
    assert_eq!(layer.source_artifact_id, None);
    assert_eq!(layer.name, "asymmetric.png");
    assert_eq!(
        imported_document.elements[0], baseline.elements[0],
        "positive-edge expansion must not translate existing layers"
    );
    for y in 0..2 {
        for x in 0..3 {
            assert_eq!(
                editor.pixels().get_pixel(x + 2, y + 3),
                imported.get_pixel(x, y)
            );
        }
    }
    assert_eq!(editor.pixels().get_pixel(6, 4).0, [247, 247, 245, 255]);

    let imported_frame = editor.pixels();
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &baseline);
    assert_eq!(editor.pixels().as_ref(), &original);
    assert!(editor.snapshot().can_redo);

    // Invalid pixels and coordinates fail before changing history, retained
    // frames/assets, or the filesystem. The prior imported asset remains owned
    // so redo can render it without decoding or host access.
    let before_failure = serde_json::to_value(editor.snapshot()).unwrap();
    let frame_before_failure = editor.pixels();
    assert!(
        editor
            .import_image(ImportImage {
                pixels: RgbaImage::new(0, 2),
                name: "empty.png".into(),
                selected_id: None,
                point: None,
            })
            .is_err()
    );
    assert!(
        editor
            .import_image(ImportImage {
                pixels: RgbaImage::new(1, 1),
                name: "bad-point.png".into(),
                selected_id: None,
                point: Some(Point {
                    x: f64::NAN,
                    y: -3.5,
                }),
            })
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(editor.snapshot()).unwrap(),
        before_failure
    );
    assert!(Arc::ptr_eq(&frame_before_failure, &editor.pixels()));
    assert!(!data.path().join("drafts").exists());

    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &imported_document);
    assert_eq!(editor.pixels(), imported_frame);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 44 })
        .unwrap();
    let assets = data.path().join("drafts").join(&id).join("assets");
    assert_eq!(fs::read_dir(&assets).unwrap().count(), 2);
    drop(editor);

    let restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &imported_document);
    assert_eq!(restored.pixels(), imported_frame);
    assert!(!restored.snapshot().can_undo);
    assert!(!restored.snapshot().can_redo);
    assert_eq!(
        restored.snapshot().document.extra["futureDocument"],
        json!({"keep": [9, 2]})
    );
    let Element::Image(restored_background) = &restored.snapshot().document.elements[0] else {
        panic!()
    };
    assert_eq!(
        restored_background.extra["futureImage"],
        json!({"keep": true})
    );
}

#[test]
fn imported_layers_keep_the_capture_they_were_dragged_from() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let pixels = RgbaImage::from_pixel(2, 2, Rgba([9, 9, 9, 255]));
    editor
        .import_sourced_images(
            [
                (
                    "Captures_other.png".into(),
                    pixels.clone(),
                    Some("other".into()),
                ),
                ("from-disk.png".into(), pixels, None),
            ],
            None,
            None,
        )
        .unwrap();
    let sources = editor
        .snapshot()
        .document
        .elements
        .iter()
        .map(|element| match element {
            Element::Image(image) => image.source_artifact_id.clone(),
            _ => panic!("only image layers were added"),
        })
        .collect::<Vec<_>>();
    assert_eq!(sources, [Some(id), Some("other".into()), None]);
}

#[test]
fn clipboard_image_batch_is_one_atomic_owned_edit() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let baseline = editor.snapshot().document.clone();
    let first = RgbaImage::from_fn(3, 2, |x, y| Rgba([31 + x as u8, 70 + y as u8, 133, 255]));
    let second = RgbaImage::from_fn(1, 4, |_, y| Rgba([219, 19 + y as u8, 53, 255]));
    let last_id = editor
        .import_images(
            [
                ("first.png".into(), first.clone()),
                ("second.png".into(), second.clone()),
            ],
            Some("capture-background".into()),
            None,
        )
        .unwrap();
    let imported = editor.snapshot().document.clone();
    assert_eq!((imported.width, imported.height), (7., 9.));
    assert_eq!(imported.elements.len(), 3);
    assert_eq!(imported.elements[0], baseline.elements[0]);
    let Element::Image(last) = &imported.elements[2] else {
        panic!()
    };
    assert_eq!(last.base.id, last_id);
    assert_eq!(
        (last.base.x, last.base.y, last.width, last.height),
        (3., 5., 1., 4.)
    );
    assert_eq!(last.name, "second.png");
    for y in 0..2 {
        for x in 0..3 {
            assert_eq!(
                editor.pixels().get_pixel(x + 2, y + 3),
                first.get_pixel(x, y)
            );
        }
    }
    for y in 0..4 {
        assert_eq!(editor.pixels().get_pixel(3, y + 5), second.get_pixel(0, y));
    }
    let frame = editor.pixels();
    editor.execute(Request::Undo).unwrap();
    assert_eq!(
        editor.snapshot().document,
        &baseline,
        "one Undo removes both images"
    );
    assert_eq!(editor.pixels().as_ref(), &original);
    assert!(!editor.snapshot().can_undo);
    let before_failure = serde_json::to_value(editor.snapshot()).unwrap();
    let prior_frame = editor.pixels();
    // The first image is valid in each failed batch. The second either fails
    // validation or makes the final canvas unrenderable; neither may publish it.
    for (invalid, expected_error) in [
        (RgbaImage::new(0, 1), "dimension"),
        (RgbaImage::new(1, 16_384), "rendering is limited"),
    ] {
        let error = editor
            .import_images(
                [
                    ("valid.png".into(), first.clone()),
                    ("invalid.png".into(), invalid),
                ],
                None,
                None,
            )
            .unwrap_err();
        assert!(error.contains(expected_error), "{error}");
        assert_eq!(
            serde_json::to_value(editor.snapshot()).unwrap(),
            before_failure
        );
        assert!(Arc::ptr_eq(&editor.pixels(), &prior_frame));
        assert!(!data.path().join("drafts").exists());
    }
    assert!(editor.import_images([], None, None).is_err());
    assert_eq!(
        serde_json::to_value(editor.snapshot()).unwrap(),
        before_failure
    );
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &imported);
    assert_eq!(editor.pixels(), frame);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 45 })
        .unwrap();
    let assets = data.path().join("drafts").join(&id).join("assets");
    assert_eq!(
        fs::read_dir(assets).unwrap().count(),
        3,
        "failed batches retain no assets"
    );
    drop(editor);
    let restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &imported);
    assert_eq!(restored.pixels(), frame);
}

#[test]
fn image_batches_keep_the_drop_edge_after_canvas_expansion() {
    // Independent 7×3 capture + 3×2 and 1×4 imports. Left/top expansion must
    // translate the target for the next image; center drops must stay stacked.
    for (point, size, positions) in [
        (Point { x: 3.5, y: 0. }, (7., 9.), [(2., 4.), (3., 0.)]),
        (Point { x: 7., y: 1.5 }, (11., 4.), [(7., 1.), (10., 0.)]),
        (Point { x: 3.5, y: 3. }, (7., 9.), [(2., 3.), (3., 5.)]),
        (Point { x: 0., y: 1.5 }, (11., 4.), [(1., 1.), (0., 0.)]),
        (Point { x: 3.5, y: 1.5 }, (7., 3.), [(2., 1.), (3., 1.)]),
    ] {
        let (data, id, _) = setup();
        let mut editor = open(data.path(), &id).unwrap();
        editor
            .import_images(
                [
                    ("first.png".into(), RgbaImage::new(3, 2)),
                    ("second.png".into(), RgbaImage::new(1, 4)),
                ],
                None,
                Some(point),
            )
            .unwrap();
        let document = editor.snapshot().document;
        assert_eq!((document.width, document.height), size, "{point:?}");
        for (image, expected) in document.elements[1..].iter().zip(positions) {
            assert_eq!((image.base().x, image.base().y), expected, "{point:?}");
        }
    }
}

#[test]
fn failed_import_render_preserves_redo_frame_and_files() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let mut off_canvas = editor.snapshot().document.clone();
    let Element::Image(target) = &mut off_canvas.elements[0] else {
        panic!()
    };
    target.base.x = 16_382.;
    editor
        .execute(Request::Commit {
            document: off_canvas.clone(),
        })
        .unwrap();
    let mut branch = off_canvas;
    branch
        .extra
        .insert("futureBranch".into(), json!("redo survives"));
    editor
        .execute(Request::Commit { document: branch })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    assert!(editor.snapshot().can_redo);

    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let frame = editor.pixels();
    let error = editor
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(1, 1, Rgba([17, 91, 203, 255])),
            name: "would-overflow.png".into(),
            selected_id: Some("capture-background".into()),
            point: Some(Point { x: 16_383., y: 1. }),
        })
        .unwrap_err();
    assert!(error.contains("rendering is limited"), "{error}");
    assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    assert!(!data.path().join("drafts").exists());
    editor.execute(Request::Redo).unwrap();
    assert_eq!(
        editor.snapshot().document.extra["futureBranch"],
        json!("redo survives")
    );
}

#[test]
fn metadata_edits_retain_pixels_and_thumbnails_without_losing_history_or_drafts() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor.refresh_layer_thumbnails();
    let before = editor.snapshot().document.clone();
    let layer_id = before.elements[0].base().id.clone();
    let frame = editor.pixels();
    let thumbnail = editor.layer_thumbnail(&layer_id).unwrap();
    for edit in [
        LayerEdit::Lock { locked: false },
        LayerEdit::Rename {
            name: "  Renamed screenshot  ".into(),
        },
    ] {
        editor
            .execute(Request::Layer {
                id: layer_id.clone(),
                edit,
            })
            .unwrap();
        editor.refresh_layer_thumbnails();
        assert!(Arc::ptr_eq(&frame, &editor.pixels()), "no canvas repaint");
        assert!(Arc::ptr_eq(
            &thumbnail,
            &editor.layer_thumbnail(&layer_id).unwrap()
        ));
    }
    let Element::Image(image) = &editor.snapshot().document.elements[0] else {
        panic!()
    };
    assert!(!image.base.locked);
    assert_eq!(image.name, "Renamed screenshot");
    assert!(editor.snapshot().unsaved_changes && editor.snapshot().can_undo);
    let renamed = editor.snapshot().document.clone();
    let encoded = editor.encode_export(png_export_options()).unwrap();
    assert_eq!(
        image::load_from_memory(&encoded).unwrap().to_rgba8(),
        original
    );
    editor.execute(Request::Undo).unwrap();
    assert!(!editor.snapshot().document.elements[0].base().locked);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &before);
    assert!(editor.snapshot().can_redo);
    assert_eq!(editor.pixels().as_ref(), &original);
    // Failed metadata commands must not consume redo or replace pixels.
    let frame = editor.pixels();
    assert!(
        editor
            .execute(Request::Layer {
                id: "missing".into(),
                edit: LayerEdit::Lock { locked: false },
            })
            .is_err()
    );
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    editor.execute(Request::Redo).unwrap();
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &renamed);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 123 })
        .unwrap();
    drop(editor);
    let mut restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &renamed);
    assert_eq!(restored.pixels().as_ref(), &original);
    assert_eq!(
        restored.encode_export(png_export_options()).unwrap(),
        encoded
    );
    // Live metadata edits still fold into one undo step and publish new names.
    let frame = restored.pixels();
    for name in ["First live name", "Second live name"] {
        restored
            .execute(Request::Live {
                key: "image-name".into(),
                request: Box::new(Request::Layer {
                    id: layer_id.clone(),
                    edit: LayerEdit::Rename { name: name.into() },
                }),
            })
            .unwrap();
        assert!(Arc::ptr_eq(&frame, &restored.pixels()));
        let Element::Image(image) = &restored.snapshot().document.elements[0] else {
            panic!()
        };
        assert_eq!(image.name, name);
    }
    restored.execute(Request::Undo).unwrap();
    assert_eq!(restored.snapshot().document, &renamed);
    // Visibility is not metadata: it must still repaint, even on a locked image.
    restored
        .execute(Request::Layer {
            id: layer_id.clone(),
            edit: LayerEdit::Lock { locked: true },
        })
        .unwrap();
    let frame = restored.pixels();
    restored
        .execute(Request::Layer {
            id: layer_id,
            edit: LayerEdit::Visibility { visible: false },
        })
        .unwrap();
    assert!(!Arc::ptr_eq(&frame, &restored.pixels()));
    // Hiding the capture reveals new_capture's #f7f7f5 solid background.
    assert_eq!(
        restored.pixels().as_ref(),
        &RgbaImage::from_pixel(7, 3, Rgba([247, 247, 245, 255]))
    );
    assert_eq!(frame.as_ref(), &original);
}

#[test]
#[ignore = "manual release benchmark"]
fn benchmark_native_metadata_4k() {
    use std::{hint::black_box, time::Instant};

    let data = tempfile::tempdir().unwrap();
    let source = RgbaImage::from_fn(3840, 2160, |x, y| {
        Rgba([
            (x * 37 + y * 11) as u8,
            (x * 3 + y * 29) as u8,
            (x ^ y) as u8,
            (x * 17 + y * 13) as u8,
        ])
    });
    let capture = captures_app::persist_screenshot(
        &data.path().join("history"),
        &source,
        CaptureMode::Region,
    )
    .unwrap();
    let mut editor = open(data.path(), &capture.entry.id).unwrap();
    editor.refresh_layer_thumbnails();
    let layer_id = editor.snapshot().document.elements[0].base().id.clone();
    let frame = editor.pixels();
    for operation in ["lock", "rename", "opacity"] {
        let mut timings = Vec::new();
        for trial in 0..6 {
            let started = Instant::now();
            for step in 0..3 {
                let edit = match operation {
                    "lock" => LayerEdit::Lock {
                        locked: (trial * 3 + step) % 2 != 0,
                    },
                    "rename" => LayerEdit::Rename {
                        name: format!("Screenshot {trial}-{step}"),
                    },
                    _ => LayerEdit::Opacity {
                        opacity: if (trial * 3 + step) % 2 == 0 {
                            73.
                        } else {
                            100.
                        },
                    },
                };
                editor
                    .execute(black_box(Request::Layer {
                        id: layer_id.clone(),
                        edit,
                    }))
                    .unwrap();
                editor.refresh_layer_thumbnails();
                black_box(serde_json::to_vec(&editor.snapshot()).unwrap());
            }
            let elapsed = started.elapsed().as_secs_f64() * 1000. / 3.;
            if trial > 0 {
                timings.push(elapsed);
            }
            if operation != "opacity" {
                assert_eq!(editor.pixels(), frame, "metadata must preserve pixels");
            }
        }
        let mut sorted = timings.clone();
        sorted.sort_by(f64::total_cmp);
        eprintln!(
            "4k native command {operation}: {:.3} ms/command; trials={timings:?}",
            sorted[sorted.len() / 2]
        );
    }
}

#[test]
fn crop_undo_branch_failure_and_retained_frames_have_transactional_semantics() {
    let (data, id, original) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let initial = editor.pixels();
    assert_eq!(initial.as_ref(), &original);
    assert!(!editor.snapshot().unsaved_changes);
    editor.execute(crop()).unwrap();
    let cropped = editor.pixels();
    assert_eq!(cropped.dimensions(), (4, 2));
    assert_eq!(cropped.get_pixel(0, 0).0, [62, 71, 19, 255]);
    assert_eq!(cropped.get_pixel(3, 1).0, [155, 142, 19, 255]);
    assert!(editor.snapshot().can_undo && editor.snapshot().unsaved_changes);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels().as_ref(), &original);
    assert!(!editor.snapshot().unsaved_changes);
    assert!(editor.snapshot().can_redo);
    let frame = editor.pixels();
    // A no-op must not destroy redo or replace the shared frame.
    editor
        .execute(Request::ResizeCanvas {
            width: 7.,
            height: 3.,
        })
        .unwrap();
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    // A rejected render must also leave redo and current pixels untouched.
    assert!(
        editor
            .execute(Request::ResizeCanvas {
                width: 16385.,
                height: 3.
            })
            .is_err()
    );
    assert!(editor.snapshot().can_redo);
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels(), cropped);
    editor.execute(Request::Undo).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 9.,
            height: 4.,
        })
        .unwrap();
    assert!(!editor.snapshot().can_redo);
    assert_eq!(editor.pixels().get_pixel(8, 3).0, [247, 247, 245, 255]);
    drop(editor);
    assert_eq!(initial.as_ref(), &original);
    assert_eq!(cropped.get_pixel(0, 0).0, [62, 71, 19, 255]);
}

#[test]
fn save_restore_discard_preserves_source_export_and_unknown_document_fields() {
    let (data, id, original) = setup();
    let capture = data.path().join("history").join(&id).join("capture.png");
    let original_bytes = fs::read(&capture).unwrap();
    let export = data.path().join("export.png");
    fs::write(&export, &original_bytes).unwrap();
    let mut editor = open(data.path(), &id).unwrap();
    let mut document = editor.snapshot().document.clone();
    document
        .extra
        .insert("futureSetting".into(), json!({"keep":true}));
    let Element::Image(image) = &mut document.elements[0] else {
        panic!()
    };
    image.original_src = OptionalNullable::Value(image.src.clone());
    image.extra.insert("futureLayer".into(), json!([2, 7]));
    editor.execute(Request::Commit { document }).unwrap();
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::SaveDraft {
            updated_at_ms: 123456,
        })
        .unwrap();
    assert!(!editor.snapshot().unsaved_changes);
    assert!(editor.snapshot().has_draft);
    let saved = editor.snapshot().document.clone();
    let pixels = editor.pixels();
    drop(editor);
    let mut restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.snapshot().document, &saved);
    assert_eq!(restored.pixels(), pixels);
    assert!(restored.snapshot().has_draft);
    assert!(!restored.snapshot().unsaved_changes);
    assert!(!restored.snapshot().can_undo);
    let folder = data.path().join("drafts").join(&id);
    assert_eq!(fs::read_dir(folder.join("assets")).unwrap().count(), 1);
    restored.execute(Request::DiscardDraft).unwrap();
    assert!(!folder.exists());
    assert!(!restored.snapshot().has_draft);
    assert!(!restored.snapshot().can_undo);
    assert_eq!(restored.pixels().as_ref(), &original);
    assert_eq!(fs::read(capture).unwrap(), original_bytes);
    assert_eq!(fs::read(export).unwrap(), original_bytes);
}

#[test]
fn failed_save_and_missing_original_discard_do_not_claim_persistence_or_destroy_draft() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor.execute(crop()).unwrap();
    fs::write(data.path().join("drafts"), b"blocked").unwrap();
    assert!(
        editor
            .execute(Request::SaveDraft { updated_at_ms: 9 })
            .is_err()
    );
    assert!(editor.snapshot().unsaved_changes);
    assert!(!editor.snapshot().has_draft);
    fs::remove_file(data.path().join("drafts")).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 10 })
        .unwrap();
    let pixels = editor.pixels();
    fs::remove_file(data.path().join("history").join(&id).join("capture.png")).unwrap();
    // The draft owns all pixels and is still openable without the original PNG.
    assert_eq!(open(data.path(), &id).unwrap().pixels(), pixels);
    assert!(editor.execute(Request::DiscardDraft).is_err());
    assert!(editor.snapshot().has_draft);
    assert!(Arc::ptr_eq(&editor.pixels(), &pixels));
    assert!(
        data.path()
            .join("drafts")
            .join(id)
            .join("manifest.json")
            .is_file()
    );
}

#[test]
fn adopted_saved_source_retains_owner_draft_and_overwrites_only_the_source() {
    let (data, owner, _) = setup();
    let root = data.path().join("history");
    let source_pixels = RgbaImage::from_pixel(5, 4, Rgba([17, 83, 129, 255]));
    let mut source =
        captures_app::persist_screenshot(&root, &source_pixels, CaptureMode::Region).unwrap();
    let destination = data.path().join("saved-copy.png");
    fs::copy(&source.image_path, &destination).unwrap();
    source.entry.saved_path = Some(destination.to_string_lossy().into_owned());
    captures_history::update_metadata(&root, &source.entry).unwrap();
    let owner_metadata = fs::read(
        root.join(&owner)
            .join(captures_history::HISTORY_METADATA_FILE),
    )
    .unwrap();
    let mut editor = open(data.path(), &owner).unwrap();
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 123 })
        .unwrap();
    let draft_pixels = editor.pixels();
    drop(editor);
    let request = || OpenRequest {
        history_root: root.clone(),
        drafts_root: data.path().join("drafts"),
        artifact_id: owner.clone(),
        source_artifact_id: Some(source.entry.id.clone()),
    };
    let mut reopened = EditorSession::open(request()).unwrap();
    assert_eq!(reopened.snapshot().artifact_id, owner);
    assert_eq!(
        reopened.snapshot().source_artifact_id,
        Some(source.entry.id.as_str())
    );
    assert_eq!(
        reopened.snapshot().original_export_path,
        Some(destination.as_path())
    );
    assert!(reopened.snapshot().has_draft);
    assert_eq!(reopened.pixels(), draft_pixels);
    reopened.execute(Request::DiscardDraft).unwrap();
    assert_eq!(reopened.pixels().as_ref(), &source_pixels);
    assert!(!data.path().join("drafts").join(&owner).exists());
    // A source-backed, draft-free open must also use the adopted pixels.
    assert_eq!(
        EditorSession::open(request()).unwrap().pixels().as_ref(),
        &source_pixels
    );
    // Restore the owner draft to exercise overwrite with its edited pixels.
    editor = open(data.path(), &owner).unwrap();
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 124 })
        .unwrap();
    reopened = EditorSession::open(request()).unwrap();
    assert!(
        reopened
            .save_original_export(&data.path().join("wrong.png"), png_export_options())
            .is_err()
    );
    reopened
        .save_original_export(&destination, png_export_options())
        .unwrap();
    assert_eq!(image::open(&destination).unwrap().to_rgba8(), *draft_pixels);
    assert_eq!(
        fs::read(
            root.join(&owner)
                .join(captures_history::HISTORY_METADATA_FILE)
        )
        .unwrap(),
        owner_metadata
    );
    reopened.execute(Request::DiscardDraft).unwrap();
    assert_eq!(reopened.pixels(), draft_pixels);
    assert!(!data.path().join("drafts").join(&owner).exists());
    assert_eq!(
        EditorSession::open(request()).unwrap().pixels(),
        draft_pixels
    );
}

#[test]
fn draft_written_after_an_overwrite_save_reopens_as_edited() {
    let data = tempfile::tempdir().unwrap();
    let root = data.path().join("history");
    let original = RgbaImage::from_fn(7, 3, |x, y| Rgba([x as u8 * 31, y as u8 * 71, 19, 255]));
    let mut capture =
        captures_app::persist_screenshot(&root, &original, CaptureMode::Region).unwrap();
    let destination = data.path().join("Screenshot.png");
    fs::copy(&capture.image_path, &destination).unwrap();
    capture.entry.saved_path = Some(destination.to_string_lossy().into_owned());
    captures_history::update_metadata(&root, &capture.entry).unwrap();
    let mut editor = open(data.path(), &capture.entry.id).unwrap();
    editor.execute(crop()).unwrap();
    let edited = editor.pixels();
    // Save replaces History's PNG with the edit before the first autosave.
    editor
        .save_original_export(&destination, png_export_options())
        .unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    drop(editor);
    assert_eq!(
        open(data.path(), &capture.entry.id).unwrap().pixels(),
        edited
    );
}

#[test]
fn draft_paths_and_hidden_original_sources_cannot_escape_owned_assets() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let frame = editor.pixels();
    let mut document = editor.snapshot().document.clone();
    let Element::Image(image) = &mut document.elements[0] else {
        panic!()
    };
    image.base.visible = false;
    image.original_src = OptionalNullable::Value("file:///etc/passwd".into());
    assert!(editor.execute(Request::Commit { document }).is_err());
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    assert!(!editor.snapshot().can_undo);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 1 })
        .unwrap();
    let manifest = data.path().join("drafts").join(&id).join("manifest.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    value["document"]["elements"][0]["src"] = json!("file:///etc/passwd");
    fs::write(&manifest, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(
        open(data.path(), &id)
            .err()
            .unwrap()
            .contains("owned draft assets")
    );
    assert!(manifest.is_file()); // Unsupported drafts stay available for other hosts.
    assert!(open(data.path(), "../outside").is_err());
}

#[test]
fn image_header_limits_reject_before_decode_and_invalid_numbers_preserve_history() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    for request in [
        Request::ResizeCanvas {
            width: f64::NAN,
            height: 3.,
        },
        Request::Crop {
            rect: Rect {
                x: 0.,
                y: f64::INFINITY,
                width: 1.,
                height: 1.,
            },
        },
    ] {
        assert!(editor.execute(request).is_err());
        assert!(!editor.snapshot().can_undo);
    }
    let oversized = RgbaImage::new(16385, 1);
    let bytes = captures_history::encode_png(&oversized).unwrap();
    fs::write(
        data.path().join("history").join(&id).join("capture.png"),
        bytes,
    )
    .unwrap();
    assert!(open(data.path(), &id).err().unwrap().contains("dimension"));
}

fn text_fonts() -> captures_history::editor_draft::FontAssets {
    captures_history::editor_draft::FontAssets {
        families: BTreeMap::from([("sans".into(), "Captures Shaping Test".into())]),
        notices: String::new(),
        files: BTreeMap::from([(
            "regular".into(),
            FontBytes::from_static(include_bytes!(
                "../../captures-image/tests/shaping-regular.ttf"
            )),
        )]),
    }
}

fn open_text(
    root: &Path,
    id: &str,
    fonts: captures_history::editor_draft::FontAssets,
) -> Result<EditorSession, String> {
    // No installed-font fallback, so results do not depend on this machine.
    EditorSession::open_with_font_fallback(
        OpenRequest {
            history_root: root.join("history"),
            drafts_root: root.join("drafts"),
            artifact_id: id.into(),
            source_artifact_id: None,
        },
        Some(fonts),
        PlatformFonts::None,
    )
}

fn add_text(editor: &mut EditorSession) {
    let mut document = editor.snapshot().document.clone();
    document.width = 200.;
    document.height = 180.;
    document.elements.push(
        serde_json::from_value(json!({
            "kind":"text", "id":"label", "x":20, "y":20, "visible":true, "locked":false,
            "opacity":100, "blendMode":"source-over", "text":"L", "fontSize":80,
            "width":100, "fontFamily":"sans", "bold":false, "italic":false,
            "align":"left", "color":"#ff0000", "background":null,
            "outlined":false, "roundedBackground":false
        }))
        .unwrap(),
    );
    editor.execute(Request::Commit { document }).unwrap();
}

#[test]
fn text_session_owns_fonts_across_edits_output_and_draft_restore() {
    fn assert_send<T: Send>() {}
    assert_send::<EditorSession>();
    let (data, id, original) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    // Original fixture L: 56 advance, 48×64 ink, baseline/centering put ink at y38.
    assert_eq!(editor.pixels().get_pixel(22, 45).0, [255, 0, 0, 255]);
    assert_eq!(editor.pixels().get_pixel(60, 60).0, [247, 247, 245, 255]);
    let painted = editor.pixels();
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels().as_ref(), &original);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels(), painted);
    let options = serde_json::from_value(json!({
        "format":"png", "quality":"preserve", "quality_value":100, "png":{}
    }))
    .unwrap();
    let encoded = editor.encode_export(options).unwrap();
    assert_eq!(
        image::load_from_memory(&encoded).unwrap().to_rgba8(),
        *painted
    );
    editor
        .execute(Request::SaveDraft { updated_at_ms: 53 })
        .unwrap();
    assert!(!editor.snapshot().unsaved_changes);
    drop(editor);

    // No system font discovery or caller bytes needed to reopen this exact frame.
    let mut restored = open(data.path(), &id).unwrap();
    assert_eq!(restored.pixels(), painted);
    let mut changed_defaults = text_fonts();
    changed_defaults
        .files
        .insert("regular".into(), FontBytes::from_static(b"new OS font"));
    assert_eq!(
        open_text(data.path(), &id, changed_defaults)
            .unwrap()
            .pixels(),
        painted
    );
    restored
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(2, 3, Rgba([0, 255, 0, 255])),
            name: "added".into(),
            selected_id: None,
            point: Some(Point { x: 130., y: 120. }),
        })
        .unwrap();
    assert_eq!(restored.pixels().get_pixel(22, 45).0, [255, 0, 0, 255]);
    restored
        .execute(Request::Crop {
            rect: Rect {
                x: 10.,
                y: 5.,
                width: 180.,
                height: 150.,
            },
        })
        .unwrap();
    assert_eq!(restored.pixels().get_pixel(12, 40).0, [255, 0, 0, 255]);
    restored
        .execute(Request::SaveDraft { updated_at_ms: 54 })
        .unwrap();
    assert_eq!(open(data.path(), &id).unwrap().pixels(), restored.pixels());
    restored.execute(Request::DiscardDraft).unwrap();
    assert_eq!(restored.pixels().as_ref(), &original);
    assert!(!data.path().join("drafts").join(&id).exists());
    // Discard abandons edits, not the current worker's text capability.
    add_text(&mut restored);
    assert_eq!(restored.pixels(), painted);
}

#[test]
fn text_failures_preserve_frames_redo_and_saved_drafts_without_fallback() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 59 })
        .unwrap();
    let draft = data.path().join("drafts").join(&id);
    let manifest = fs::read(draft.join("manifest.json")).unwrap();
    let painted = editor.pixels();
    editor
        .execute(Request::ResizeCanvas {
            width: 210.,
            height: 180.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let frame = editor.pixels();
    for control_character in [false, true] {
        let mut document = editor.snapshot().document.clone();
        let Element::Text(label) = document.elements.last_mut().unwrap() else {
            panic!()
        };
        if control_character {
            label.text = "L\u{0085}L".into();
        } else {
            label.font_family = "missing".into();
        }
        assert!(editor.execute(Request::Commit { document }).is_err());
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(Arc::ptr_eq(&frame, &editor.pixels()));
        assert!(editor.snapshot().can_redo);
        assert_eq!(fs::read(draft.join("manifest.json")).unwrap(), manifest);
    }
    let font_path = draft.join("fonts/regular.font");
    let bytes = fs::read(&font_path).unwrap();
    fs::remove_file(&font_path).unwrap();
    assert!(open_text(data.path(), &id, text_fonts()).is_err());
    assert_eq!(fs::read(draft.join("manifest.json")).unwrap(), manifest);
    fs::write(&font_path, b"corrupt").unwrap();
    assert!(
        open_text(data.path(), &id, text_fonts())
            .err()
            .unwrap()
            .contains("font")
    );
    assert_eq!(fs::read(draft.join("manifest.json")).unwrap(), manifest);
    fs::write(font_path, bytes).unwrap();
    assert_eq!(open(data.path(), &id).unwrap().pixels(), painted);
}

#[test]
fn text_selection_move_resize_rotation_and_saved_pixels_share_one_session() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    assert_eq!(
        editor
            .snapshot()
            .document
            .hit_test(Point { x: 60., y: 60. }, 0.)
            .unwrap()
            .unwrap()
            .base()
            .id,
        "label"
    );
    editor
        .execute(Request::Layer {
            id: "label".into(),
            edit: LayerEdit::DragMove {
                delta_x: 30.,
                delta_y: 40.,
                display_scale: 2.,
            },
        })
        .unwrap();
    assert_eq!(editor.pixels().get_pixel(52, 85).0, [255, 0, 0, 255]);
    editor
        .execute(Request::Layer {
            id: "label".into(),
            edit: LayerEdit::Rotate {
                radians: std::f64::consts::FRAC_PI_2,
            },
        })
        .unwrap();
    assert_eq!(editor.pixels().get_pixel(120, 65).0, [255, 0, 0, 255]);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 61 })
        .unwrap();
    assert_eq!(open(data.path(), &id).unwrap().pixels(), editor.pixels());
    editor.execute(Request::Undo).unwrap();
    editor
        .execute(Request::Layer {
            id: "label".into(),
            edit: LayerEdit::Resize {
                handle: captures_app::editor::ResizeHandle::E,
                current: Point { x: 200., y: 110. },
                display_scale: 2.,
                lock_aspect: false,
            },
        })
        .unwrap();
    let Element::Text(text) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(
        (text.base.x, text.base.y, text.width, text.font_size),
        (50., 60., 150., 80.)
    );
    assert_eq!(text.auto_width, Some(false));
    let resized = editor.pixels();
    editor.execute(Request::Undo).unwrap();
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels(), resized);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 62 })
        .unwrap();
    assert_eq!(open(data.path(), &id).unwrap().pixels(), resized);
}

#[test]
fn measured_text_frames_keep_picking_resize_rotation_and_trim_in_sync() {
    use captures_app::editor::ResizeHandle;

    let rotate_point = |point: Point, pivot: Point, angle: f64| Point {
        x: pivot.x + (point.x - pivot.x) * angle.cos() - (point.y - pivot.y) * angle.sin(),
        y: pivot.y + (point.x - pivot.x) * angle.sin() + (point.y - pivot.y) * angle.cos(),
    };

    // The fixture font advances L by .7em and i by .2em; the old estimate is
    // .56em for both. These columns disagree with it in opposite directions.
    for (content, expected_height, estimated_height) in [("LL", 100., 50.), ("iiii", 50., 100.)] {
        let (data, id, _) = setup();
        let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
        add_text(&mut editor);
        let mut document = editor.snapshot().document.clone();
        document.width = 400.;
        document.height = 400.;
        document.elements.remove(0);
        let Element::Text(text) = &mut document.elements[0] else {
            panic!()
        };
        text.text = content.into();
        text.font_size = 40.;
        text.width = 50.;
        text.auto_width = Some(false);
        text.base.x = 120.;
        text.base.y = 100.;
        text.base.rotation = Some(0.3);
        editor.execute(Request::Commit { document }).unwrap();
        let snapshot = editor.snapshot();
        let text = match &snapshot.document.elements[0] {
            Element::Text(text) => text,
            _ => unreachable!(),
        };
        assert_eq!(
            snapshot.text_bounds.bounds(text).unwrap().height,
            expected_height
        );
        assert_eq!(
            snapshot.document.elements[0]
                .selection_bounds()
                .unwrap()
                .height,
            estimated_height
        );
        let pivot = Point {
            x: 145.,
            y: 100. + estimated_height / 2.,
        };
        let expected = [
            Point { x: 120., y: 100. },
            Point { x: 170., y: 100. },
            Point {
                x: 170.,
                y: 100. + expected_height,
            },
            Point {
                x: 120.,
                y: 100. + expected_height,
            },
        ]
        .map(|point| rotate_point(point, pivot, 0.3));
        let outline = snapshot.selection_outlines["label"];
        for (actual, expected) in outline.into_iter().zip(expected) {
            assert!((actual.x - expected.x).abs() < 1e-8 && (actual.y - expected.y).abs() < 1e-8);
        }
        let point = rotate_point(Point { x: 140., y: 175. }, pivot, 0.3);
        let hit = snapshot
            .document
            .hit_test_with(point, 0., &mut |text| snapshot.text_bounds.bounds(text))
            .unwrap();
        assert_eq!(hit.is_some(), content == "LL");
        let pixels = editor.pixels();
        for edit in [
            LayerEdit::Resize {
                handle: ResizeHandle::E,
                current: rotate_point(
                    Point {
                        x: 230.,
                        y: 100. + expected_height / 2.,
                    },
                    pivot,
                    0.3,
                ),
                display_scale: 1.,
                lock_aspect: false,
            },
            LayerEdit::Rotate { radians: -0.7 },
        ] {
            let before = serde_json::to_value(editor.snapshot()).unwrap();
            let published = editor.pixels();
            let is_resize = matches!(edit, LayerEdit::Resize { .. });
            let preview = editor
                .preview_drawing_with_geometry(Request::Layer {
                    id: "label".into(),
                    edit: edit.clone(),
                })
                .unwrap();
            assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
            assert!(Arc::ptr_eq(&published, &editor.pixels()));
            let after = preview.selection_outlines["label"];
            let anchor = |points: [Point; 4]| {
                if is_resize {
                    Point {
                        x: (points[0].x + points[3].x) / 2.,
                        y: (points[0].y + points[3].y) / 2.,
                    }
                } else {
                    Point {
                        x: (points[0].x + points[2].x) / 2.,
                        y: (points[0].y + points[2].y) / 2.,
                    }
                }
            };
            assert!((anchor(after).x - anchor(outline).x).abs() < 1e-8);
            assert!((anchor(after).y - anchor(outline).y).abs() < 1e-8);
            editor
                .execute(Request::Layer {
                    id: "label".into(),
                    edit,
                })
                .unwrap();
            assert_eq!(editor.pixels(), preview.pixels);
            assert_eq!(editor.snapshot().text_bounds, &preview.text_bounds);
            assert_eq!(editor.snapshot().selection_outlines["label"], after);
            editor.execute(Request::Undo).unwrap();
        }
        editor
            .execute(begin_existing_text_input("geometry", "label"))
            .unwrap();
        let layout = editor.snapshot().active_text_input.unwrap().layout.unwrap();
        assert_eq!(layout.frame.height, expected_height);
        assert!(
            (layout.frame.x + layout.frame.width / 2. - (outline[0].x + outline[2].x) / 2.).abs()
                < 1e-8
        );
        editor
            .execute(finish_text_input("geometry", false))
            .unwrap();
        assert_eq!(editor.pixels(), pixels);
        let bounds = editor
            .snapshot()
            .document
            .visible_content_bounds_with(&mut |text| editor.snapshot().text_bounds.bounds(text))
            .unwrap()
            .unwrap();
        let trim = captures_app::editor_canvas::trim_frame(bounds);
        editor.execute(Request::TrimCanvas).unwrap();
        assert_eq!(
            (
                editor.snapshot().document.width,
                editor.snapshot().document.height
            ),
            (trim.width, trim.height)
        );
        editor.execute(Request::Undo).unwrap();
        editor
            .execute(Request::SaveDraft { updated_at_ms: 63 })
            .unwrap();
        let reopened = open(data.path(), &id).unwrap();
        assert_eq!(
            reopened.snapshot().text_bounds,
            editor.snapshot().text_bounds
        );
        assert_eq!(
            reopened.snapshot().selection_outlines,
            editor.snapshot().selection_outlines
        );
        assert_eq!(reopened.pixels(), pixels);
    }
}

#[test]
fn identical_layer_ids_measure_their_own_pinned_fonts_after_reopen() {
    let (regular_data, regular_id, _) = setup();
    let (bold_data, bold_id, _) = setup();
    let mut bold_fonts = text_fonts();
    bold_fonts.files.insert(
        "regular".into(),
        FontBytes::from_static(include_bytes!(
            "../../captures-image/tests/shaping-bold.ttf"
        )),
    );
    let mut regular = open_text(regular_data.path(), &regular_id, text_fonts()).unwrap();
    let mut bold = open_text(bold_data.path(), &bold_id, bold_fonts.clone()).unwrap();
    for editor in [&mut regular, &mut bold] {
        add_text(editor);
        let mut document = editor.snapshot().document.clone();
        let Element::Text(text) = document.elements.last_mut().unwrap() else {
            panic!()
        };
        text.text = "LL".into();
        text.width = 120.;
        text.auto_width = Some(false);
        editor.execute(Request::Commit { document }).unwrap();
    }
    // At 80px, two regular L advances total 112px; the bold face needs 128px.
    assert_eq!(regular.snapshot().text_bounds.0["label"].height, 100.);
    assert_eq!(bold.snapshot().text_bounds.0["label"].height, 200.);
    regular
        .execute(Request::SaveDraft { updated_at_ms: 64 })
        .unwrap();
    let restored = open_text(regular_data.path(), &regular_id, bold_fonts).unwrap();
    assert_eq!(
        restored.snapshot().text_bounds,
        regular.snapshot().text_bounds
    );
    assert_eq!(restored.pixels(), regular.pixels());
}

fn create_text_request(text: &str) -> Request {
    serde_json::from_value(json!({
        "operation":"create_text", "point":{"x":20,"y":20}, "text":text,
        "fontSize":80, "fontFamily":"sans", "color":"#ff0000"
    }))
    .unwrap()
}

fn styled_text_request(text: &str, preset: &str, point: Point, font_size: f64) -> Request {
    serde_json::from_value(json!({
        "operation":"create_text", "point":point, "text":text,
        "fontSize":font_size, "fontFamily":"caller-must-not-win",
        "color":"#2174c5", "stylePreset":preset
    }))
    .unwrap()
}

fn edit_text_request(id: &str, patch: serde_json::Value) -> Request {
    serde_json::from_value(json!({"operation":"edit_text", "id":id, "patch":patch})).unwrap()
}

fn begin_new_text_input(input_id: &str, text: &str, preset: Option<&str>) -> Request {
    serde_json::from_value(json!({
        "operation":"begin_text_input", "input_id":input_id,
        "target":{"kind":"new", "create":{
            "point":{"x":100,"y":20}, "text":text, "fontSize":80,
            "fontFamily":"sans", "color":"#ff0000", "stylePreset":preset
        }}
    }))
    .unwrap()
}

fn begin_existing_text_input(input_id: &str, id: &str) -> Request {
    serde_json::from_value(json!({
        "operation":"begin_text_input", "input_id":input_id,
        "target":{"kind":"existing", "id":id}
    }))
    .unwrap()
}

fn update_text_input(input_id: &str, text: &str) -> Request {
    serde_json::from_value(json!({
        "operation":"update_text_input", "input_id":input_id, "text":text
    }))
    .unwrap()
}

fn finish_text_input(input_id: &str, commit: bool) -> Request {
    serde_json::from_value(json!({
        "operation":"finish_text_input", "input_id":input_id, "commit":commit
    }))
    .unwrap()
}

fn png_export_options() -> captures_app::editor_session::ExportOptions {
    serde_json::from_value(json!({
        "format":"png", "quality":"preserve", "quality_value":100, "png":{}
    }))
    .unwrap()
}

#[test]
fn transient_new_text_previews_commit_as_one_history_step() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 240.,
            height: 220.,
        })
        .unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 90 })
        .unwrap();
    let before = editor.snapshot().document.clone();
    let before_pixels = editor.pixels();
    let can_undo = editor.snapshot().can_undo;

    editor
        .execute(begin_new_text_input("typing-1", "", None))
        .unwrap();
    // The hidden new layer leaves the canvas as it was.
    assert_eq!(editor.pixels(), before_pixels);
    let active = serde_json::to_value(editor.snapshot()).unwrap();
    assert_eq!(active["active_text_input"]["input_id"], "typing-1");
    assert_eq!(active["active_text_input"]["is_new"], true);
    assert!(active["active_text_input"]["layer_id"].as_str().is_some());
    assert_eq!(editor.snapshot().can_undo, can_undo);
    assert!(!editor.snapshot().unsaved_changes);

    editor
        .execute(update_text_input("typing-1", "L\nL"))
        .unwrap();
    editor.execute(update_text_input("typing-1", "LL")).unwrap();
    let preview = editor.snapshot().document.clone();
    let preview_pixels = editor.pixels();
    let Element::Text(preview_text) = preview.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(preview_text.text, "LL");
    // The host draws the typed layer in its inline editor; the preview omits it.
    assert_eq!(preview_pixels, before_pixels);
    let layout = editor
        .snapshot()
        .active_text_input
        .unwrap()
        .layout
        .expect("inline editor layout for the typed layer");
    assert_eq!(
        (layout.frame.x, layout.frame.y),
        (preview_text.base.x, preview_text.base.y)
    );
    assert_eq!(layout.frame.width, preview_text.width);
    editor.execute(finish_text_input("typing-1", true)).unwrap();
    assert!(editor.snapshot().active_text_input.is_none());
    assert_eq!(editor.snapshot().document, &preview);
    assert_ne!(editor.pixels(), preview_pixels);
    assert!(editor.snapshot().unsaved_changes);

    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &before);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &preview);
}

#[test]
fn transient_cancel_preserves_existing_redo_document_pixels_and_draft() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 91 })
        .unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 210.,
            height: 180.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    let before = editor.snapshot().document.clone();
    let before_pixels = editor.pixels();
    let manifest = data.path().join("drafts").join(&id).join("manifest.json");
    let saved = fs::read(&manifest).unwrap();
    assert!(editor.snapshot().can_redo);

    editor
        .execute(begin_existing_text_input("editing", "label"))
        .unwrap();
    editor.execute(update_text_input("editing", "LL")).unwrap();
    assert_ne!(editor.snapshot().document, &before);
    assert!(editor.snapshot().can_redo);
    assert!(!editor.snapshot().unsaved_changes);
    editor.execute(finish_text_input("editing", false)).unwrap();

    assert_eq!(editor.snapshot().document, &before);
    assert!(Arc::ptr_eq(&before_pixels, &editor.pixels()));
    assert!(editor.snapshot().can_redo);
    assert!(!editor.snapshot().unsaved_changes);
    assert_eq!(fs::read(manifest).unwrap(), saved);
}

#[test]
fn transient_blank_and_unchanged_finishes_have_shipping_commit_semantics() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 92 })
        .unwrap();
    let with_label = editor.snapshot().document.clone();

    editor
        .execute(begin_existing_text_input("unchanged", "label"))
        .unwrap();
    editor
        .execute(finish_text_input("unchanged", true))
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document.elements.len(), 1);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &with_label);

    editor
        .execute(begin_new_text_input("blank-new", "\u{feff}\t", None))
        .unwrap();
    editor
        .execute(finish_text_input("blank-new", true))
        .unwrap();
    assert_eq!(editor.snapshot().document, &with_label);

    editor
        .execute(begin_existing_text_input("blank-existing", "label"))
        .unwrap();
    editor
        .execute(update_text_input("blank-existing", " \n\u{00a0}"))
        .unwrap();
    editor
        .execute(finish_text_input("blank-existing", true))
        .unwrap();
    assert_eq!(editor.snapshot().document.elements.len(), 1);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &with_label);
}

#[test]
fn transient_off_canvas_text_renders_expanded_preview_reverts_blank_and_fits_commit() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 240.,
            height: 220.,
        })
        .unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 93 })
        .unwrap();
    let before = editor.snapshot().document.clone();
    let before_pixels = editor.pixels();

    let begin_at = |input_id: &str, x: f64, y: f64, font_size: f64| -> Request {
        serde_json::from_value(json!({
            "operation": "begin_text_input",
            "input_id": input_id,
            "target": {
                "kind": "new",
                "create": {
                    "point": {"x": x, "y": y},
                    "text": "",
                    "fontSize": font_size,
                    "fontFamily": "sans",
                    "color": "#ff0000"
                }
            }
        }))
        .unwrap()
    };

    // 1. Clicking fully above the canvas expands the transient document AND
    // renders matching expanded pixels; committing while blank restores the
    // original canvas without pushing an undo step.
    editor
        .execute(begin_at("above-blank", 40., -120., 32.))
        .unwrap();
    let expanded_doc = editor.snapshot().document.clone();
    assert!(expanded_doc.height > before.height);
    assert_eq!(
        editor.pixels().dimensions(),
        (expanded_doc.width as u32, expanded_doc.height as u32),
        "begin_text_input must render expanded pixels instead of reusing the unexpanded frame"
    );
    assert!(expanded_doc.elements[0].base().y > before.elements[0].base().y);
    editor
        .execute(finish_text_input("above-blank", true))
        .unwrap();
    assert_eq!(editor.snapshot().document, &before);
    assert!(Arc::ptr_eq(&before_pixels, &editor.pixels()));

    // 2. Clicking above, typing, and committing fits the canvas and undoes in one step.
    editor
        .execute(begin_at("above-commit", 40., -120., 32.))
        .unwrap();
    editor
        .execute(update_text_input("above-commit", "L\nL"))
        .unwrap();
    editor
        .execute(finish_text_input("above-commit", true))
        .unwrap();
    let committed = editor.snapshot().document.clone();
    assert!(committed.height > before.height);
    assert_eq!(committed.elements.len(), before.elements.len() + 1);
    assert_eq!(
        editor.pixels().dimensions(),
        (committed.width as u32, committed.height as u32)
    );
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &before);

    // 3. Clicking below the canvas and typing multiple lines grows the final
    // canvas height past the initial 1-line placeholder so later lines are not clipped.
    editor
        .execute(begin_at("below-multi", 40., 260., 32.))
        .unwrap();
    let placeholder_height = editor.snapshot().document.height;
    assert!(placeholder_height > before.height);
    editor
        .execute(update_text_input("below-multi", "L\nL\nL"))
        .unwrap();
    editor
        .execute(finish_text_input("below-multi", true))
        .unwrap();
    let multi_doc = editor.snapshot().document.clone();
    assert!(
        multi_doc.height > placeholder_height,
        "committed multiline text below canvas should expand past the 1-line placeholder"
    );
    assert_eq!(
        editor.pixels().dimensions(),
        (multi_doc.width as u32, multi_doc.height as u32)
    );
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &before);

    // 4. Clicking left of the canvas where the 8-em blank placeholder overlaps
    // x = 0 does not expand on begin, but typing short text that shrinks fully
    // outside x < 0 still expands the canvas on commit so the text is not lost.
    editor
        .execute(begin_at("left-shrink", -120., 40., 32.))
        .unwrap();
    assert_eq!(editor.snapshot().document.width, before.width);
    editor
        .execute(update_text_input("left-shrink", "L"))
        .unwrap();
    editor
        .execute(finish_text_input("left-shrink", true))
        .unwrap();
    let left_doc = editor.snapshot().document.clone();
    assert!(
        left_doc.width > before.width,
        "short text typed left of canvas must expand canvas on commit"
    );
    let placed = left_doc.elements.last().unwrap().base();
    assert!(
        placed.x >= 0.,
        "placed text should sit inside expanded canvas"
    );
    assert_eq!(
        editor.pixels().dimensions(),
        (left_doc.width as u32, left_doc.height as u32)
    );
}

#[test]
fn transient_updates_preserve_anchor_metadata_and_last_accepted_preview() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    let mut document = editor.snapshot().document.clone();
    let Element::Text(label) = document.elements.last_mut().unwrap() else {
        panic!()
    };
    label.align = "right".into();
    label.auto_width = Some(true);
    label.width = 110.;
    label.extra.insert("future".into(), json!({"keep":23}));
    editor.execute(Request::Commit { document }).unwrap();

    editor
        .execute(begin_existing_text_input("anchor", "label"))
        .unwrap();
    assert!(
        editor
            .execute(update_text_input("stale", "must not apply"))
            .unwrap_err()
            .contains("stale")
    );
    assert!(
        editor
            .execute(finish_text_input("stale", true))
            .unwrap_err()
            .contains("stale")
    );
    editor.execute(update_text_input("anchor", "fi")).unwrap();
    let accepted = editor.snapshot().document.clone();
    let accepted_pixels = editor.pixels();
    let Element::Text(label) = accepted.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(label.base.x + label.width, 130.);
    assert_eq!(label.extra["future"], json!({"keep":23}));
    // The Layers row follows the live preview, like shipping's first-line name.
    let row = &editor.snapshot().layer_rows["label"];
    assert_eq!(
        (row.name.as_str(), row.kind, row.icon),
        ("fi", "Text", "text")
    );
    assert_eq!(
        editor.snapshot().selection_outlines["label"],
        accepted
            .elements
            .last()
            .unwrap()
            .selection_outline()
            .unwrap()
    );
    assert!(
        editor
            .execute(update_text_input("anchor", "L\u{0085}L"))
            .unwrap_err()
            .contains("one line")
    );
    assert_eq!(editor.snapshot().document, &accepted);
    assert!(Arc::ptr_eq(&accepted_pixels, &editor.pixels()));
    assert_eq!(
        editor.snapshot().active_text_input.unwrap().input_id,
        "anchor"
    );

    editor.execute(finish_text_input("anchor", true)).unwrap();
    editor
        .execute(begin_new_text_input("centered", "L", Some("box")))
        .unwrap();
    editor.execute(update_text_input("centered", "fi")).unwrap();
    let Element::Text(centered) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(centered.align, "center");
    assert_eq!(centered.base.x + centered.width / 2., 100.);
}

#[test]
fn active_text_input_gates_persistence_exports_imports_and_other_commands() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 93 })
        .unwrap();
    let document = editor.snapshot().document.clone();
    let pixels = editor.pixels();
    editor
        .execute(begin_existing_text_input("gate", "label"))
        .unwrap();
    // The preview omits the edited label (the host draws it); refused
    // commands must leave that preview untouched.
    let preview = editor.pixels();
    assert_ne!(preview, pixels);

    for request in [
        Request::Undo,
        Request::Crop {
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 3.,
                height: 2.,
            },
        },
        Request::SaveDraft { updated_at_ms: 94 },
        Request::DiscardDraft,
        begin_existing_text_input("nested", "label"),
    ] {
        let error = editor.execute(request).unwrap_err();
        assert!(error.contains("Finish or cancel"), "{error}");
    }
    let error = editor
        .import_image(ImportImage {
            pixels: RgbaImage::new(1, 1),
            name: "blocked".into(),
            selected_id: None,
            point: None,
        })
        .unwrap_err();
    assert!(error.contains("Finish or cancel"));
    assert!(
        editor
            .encode_export(png_export_options())
            .unwrap_err()
            .contains("Finish or cancel")
    );
    assert!(
        editor
            .save_original_export(Path::new("not-the-original.png"), png_export_options())
            .unwrap_err()
            .contains("Finish or cancel")
    );
    editor.execute(Request::Snapshot).unwrap();
    assert_eq!(editor.snapshot().document, &document);
    assert!(Arc::ptr_eq(&preview, &editor.pixels()));
    editor.execute(finish_text_input("gate", false)).unwrap();
    assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
}

#[test]
fn text_input_begin_validates_token_and_canvas_editability() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    assert!(
        editor
            .execute(begin_existing_text_input("", "label"))
            .unwrap_err()
            .contains("nonempty")
    );
    for edit in [
        LayerEdit::Lock { locked: true },
        LayerEdit::Visibility { visible: false },
    ] {
        editor
            .execute(Request::Layer {
                id: "label".into(),
                edit,
            })
            .unwrap();
        assert!(
            editor
                .execute(begin_existing_text_input("blocked", "label"))
                .unwrap_err()
                .contains("visible, unlocked")
        );
        editor.execute(Request::Undo).unwrap();
    }
    // Inspector property edits retain their shipping hidden/locked behavior.
    editor
        .execute(Request::Layer {
            id: "label".into(),
            edit: LayerEdit::Lock { locked: true },
        })
        .unwrap();
    editor
        .execute(edit_text_request("label", json!({"text":"LL"})))
        .unwrap();
}

#[test]
fn text_shadow_projection_and_partial_patches_use_current_font_size() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    let original = editor.snapshot().document.clone();
    let snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    let shadow = &snapshot["text_shadow_styles"]["label"];
    assert_eq!(shadow["color"], "#000000");
    assert_eq!(shadow["opacity"], 45.);
    assert!((shadow["blur"].as_f64().unwrap() - 14.96).abs() < 1e-10);
    assert_eq!(
        (shadow["offsetX"].as_f64(), shadow["offsetY"].as_f64()),
        (Some(0.), Some(6.))
    );
    assert!(
        snapshot["document"]["elements"][1]
            .get("dropShadowStyle")
            .is_none()
    );
    assert_eq!(editor.snapshot().document, &original);
    editor
        .execute(edit_text_request(
            "label",
            json!({
                "fontSize":100, "dropShadowStyle":{"color":"#0000ff"}
            }),
        ))
        .unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert!(label.has_drop_shadow());
    let style = label.drop_shadow_style.as_ref().unwrap();
    assert_eq!(style.color, "#0000ff");
    assert!(
        (style.blur - 18.7).abs() < 1e-10,
        "resolve defaults after the size edit"
    );
    assert_eq!(
        (style.opacity, style.offset_x, style.offset_y),
        (45., 0., 7.)
    );
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &original);
}

#[test]
fn custom_text_shadow_edits_preserve_width_pixels_metadata_and_saved_reopen() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    let mut document = editor.snapshot().document.clone();
    let Element::Text(label) = document.elements.last_mut().unwrap() else {
        panic!()
    };
    label.width = 110.;
    label.auto_width = Some(true);
    label.base.locked = true;
    label.drop_shadow_style = Some(
        serde_json::from_value(json!({
            "color":"#000000", "opacity":45, "blur":6, "offsetX":0, "offsetY":2, "futureShadow":19
        }))
        .unwrap(),
    );
    editor.execute(Request::Commit { document }).unwrap();
    let before = editor.pixels();
    editor
        .execute(edit_text_request(
            "label",
            json!({"dropShadowStyle":{
                "color":"#0000ff", "opacity":100, "blur":0, "offsetX":80, "offsetY":0
            }}),
        ))
        .unwrap();
    let accepted = editor.snapshot().document.clone();
    let Element::Text(label) = accepted.elements.last().unwrap() else {
        panic!()
    };
    assert!(label.has_drop_shadow());
    assert_eq!((label.base.x, label.base.y, label.width), (20., 20., 110.));
    assert_eq!(
        label.drop_shadow_style.as_ref().unwrap().extra["futureShadow"],
        19
    );
    let painted = editor.pixels();
    assert_eq!(painted.get_pixel(102, 45).0, [0, 0, 255, 255]);
    assert!(
        editor
            .execute(edit_text_request(
                "label",
                json!({
                    "color":"invalid", "dropShadowStyle":{"offsetX":12}
                })
            ))
            .is_err()
    );
    assert_eq!(editor.snapshot().document, &accepted);
    assert!(Arc::ptr_eq(&editor.pixels(), &painted));
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels(), before);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels(), painted);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 85 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, &accepted);
    assert_eq!(reopened.pixels(), painted);
    editor
        .execute(edit_text_request(
            "label",
            json!({"dropShadowStyle":{
                "opacity":-1, "blur":101, "offsetX":-501, "offsetY":501
            }}),
        ))
        .unwrap();
    let style = &editor.snapshot().text_shadow_styles["label"];
    assert_eq!(
        (style.opacity, style.blur, style.offset_x, style.offset_y),
        (0., 100., -500., 500.)
    );
    assert_eq!(style.extra["futureShadow"], 19);
}

#[test]
fn outlined_text_is_paint_only_transactional_undoable_and_persisted() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    let mut document = editor.snapshot().document.clone();
    let Element::Text(label) = document.elements.last_mut().unwrap() else {
        panic!()
    };
    label.auto_width = Some(true);
    label.width = 110.; // Do not refit this authored width on a paint-only change.
    label.base.locked = true;
    editor.execute(Request::Commit { document }).unwrap();
    let before = editor.pixels();
    editor
        .execute(edit_text_request("label", json!({"outlined":true})))
        .unwrap();
    let enabled = editor.snapshot().document.clone();
    let Element::Text(label) = enabled.elements.last().unwrap() else {
        panic!()
    };
    assert!(label.outlined);
    assert_eq!((label.base.x, label.base.y, label.width), (20., 20., 110.));
    let painted = editor.pixels();
    assert_ne!(painted, before);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels(), before);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels(), painted);
    let accepted = editor.pixels();
    assert!(
        editor
            .execute(edit_text_request(
                "label",
                json!({"outlined":false,"color":"invalid"})
            ))
            .is_err()
    );
    assert_eq!(editor.snapshot().document, &enabled);
    assert!(Arc::ptr_eq(&editor.pixels(), &accepted));
    editor
        .execute(Request::SaveDraft { updated_at_ms: 83 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, &enabled);
    assert_eq!(reopened.pixels(), painted);
    editor
        .execute(edit_text_request("label", json!({"outlined":false})))
        .unwrap();
    assert_eq!(editor.pixels(), before);
}

#[test]
fn unsupported_outline_glyphs_reject_visible_and_hidden_property_edits() {
    for visible in [true, false] {
        let (data, id, _) = setup();
        let mut fonts = text_fonts();
        fonts.files.insert(
            "regular".into(),
            FontBytes::from_static(include_bytes!(
                "../../captures-image/tests/shaping-bitmap.ttf"
            )),
        );
        let mut editor = open_text(data.path(), &id, fonts).unwrap();
        add_text(&mut editor);
        let mut document = editor.snapshot().document.clone();
        let Element::Text(label) = document.elements.last_mut().unwrap() else {
            panic!()
        };
        label.text = "A".into();
        label.base.visible = visible;
        editor.execute(Request::Commit { document }).unwrap();
        let before = serde_json::to_value(editor.snapshot()).unwrap();
        let frame = editor.pixels();
        assert!(
            editor
                .execute(edit_text_request("label", json!({"outlined":true})))
                .err()
                .unwrap()
                .contains("monochrome scalable")
        );
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(Arc::ptr_eq(&editor.pixels(), &frame));
    }
}

#[test]
fn text_shadow_toggle_preserves_custom_style_width_undo_and_saved_pixels() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    let mut document = editor.snapshot().document.clone();
    let Element::Text(label) = document.elements.last_mut().unwrap() else {
        panic!()
    };
    label.auto_width = Some(true);
    label.width = 110.; // Deliberately differs from measured auto-width.
    label.base.locked = true; // Property edits are allowed, movement is not.
    label.drop_shadow_style = Some(
        serde_json::from_value(json!({
            "color":"#0000ff", "opacity":100, "blur":0, "offsetX":80, "offsetY":0,
            "futureShadowMetadata":17
        }))
        .unwrap(),
    );
    let style = label.drop_shadow_style.clone();
    editor.execute(Request::Commit { document }).unwrap();
    let before = editor.pixels();
    editor
        .execute(edit_text_request("label", json!({"dropShadow":true})))
        .unwrap();
    let enabled = editor.snapshot().document.clone();
    let Element::Text(label) = enabled.elements.last().unwrap() else {
        panic!()
    };
    assert!(label.has_drop_shadow());
    assert_eq!((label.base.x, label.base.y, label.width), (20., 20., 110.));
    assert_eq!(label.drop_shadow_style, style);
    let pixels = editor.pixels();
    assert_eq!(pixels.get_pixel(102, 45).0, [0, 0, 255, 255]);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.pixels(), before);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.pixels(), pixels);
    let accepted_pixels = editor.pixels();
    assert!(
        editor
            .execute(edit_text_request(
                "label",
                json!({"dropShadow":false,"color":"invalid"})
            ))
            .is_err()
    );
    assert_eq!(editor.snapshot().document, &enabled);
    assert!(Arc::ptr_eq(&editor.pixels(), &accepted_pixels));
    editor
        .execute(edit_text_request("label", json!({"dropShadow":false})))
        .unwrap();
    assert_eq!(editor.pixels(), before);
    editor
        .execute(edit_text_request("label", json!({"dropShadow":true})))
        .unwrap();
    assert_eq!(editor.snapshot().document, &enabled);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 81 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, &enabled);
    assert_eq!(reopened.pixels(), pixels);
}

#[test]
fn typed_text_creation_uses_fresh_ids_measured_width_pixels_and_one_undo_step() {
    let (data, id, _) = setup();
    let mut fonts = text_fonts();
    fonts.files.insert(
        "bold".into(),
        FontBytes::from_static(include_bytes!(
            "../../captures-image/tests/shaping-bold.ttf"
        )),
    );
    let mut editor = open_text(data.path(), &id, fonts).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 200.,
            height: 180.,
        })
        .unwrap();
    let before = editor.snapshot().document.clone();
    let frame = editor.pixels();
    editor.execute(create_text_request("L")).unwrap();
    let created = editor.snapshot().document.clone();
    let Element::Text(label) = created.elements.last().unwrap() else {
        panic!()
    };
    assert!(label.bold);
    assert_eq!((label.base.x, label.base.y, label.width), (20., 20., 92.)); // Bold: 64 advance + 28 inset.
    assert_eq!(label.auto_width, Some(true));
    assert!(!label.base.locked && label.base.visible);
    assert_eq!(created.elements[0], before.elements[0]);
    assert_eq!(editor.pixels().get_pixel(22, 45).0, [255, 0, 0, 255]);
    assert!(!Arc::ptr_eq(&frame, &editor.pixels()));
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &before);
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &created);
    editor.execute(create_text_request("")).unwrap();
    let Element::Text(blank) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_ne!(blank.base.id, label.base.id);
    assert_eq!(blank.width, 640.); // Shipping eight-em composing field.
    editor
        .execute(Request::SaveDraft { updated_at_ms: 71 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, editor.snapshot().document);
    assert_eq!(reopened.pixels(), editor.pixels());
}

#[test]
fn styled_text_creation_matches_shipping_treatments_and_fractional_placement() {
    let (data, id, _) = setup();
    let mut fonts = text_fonts();
    fonts
        .families
        .insert("mono".into(), "Captures Shaping Test".into());
    fonts
        .families
        .insert("rounded".into(), "Captures Shaping Test".into());
    let mut editor = open_text(data.path(), &id, fonts).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 320.,
            height: 180.,
        })
        .unwrap();

    let point = Point {
        x: 151.75,
        y: 22.125,
    };
    let size = 31.25;
    for preset in ["standard", "rounded", "outlined", "mono"] {
        editor
            .execute(styled_text_request("", preset, point, size))
            .unwrap();
        let Element::Text(text) = editor.snapshot().document.elements.last().unwrap() else {
            panic!()
        };
        assert_eq!(
            (text.base.x, text.base.y, text.width),
            (151.75, 22.125, 250.)
        );
        assert_eq!(text.align, "left");
        assert!(text.bold);
        assert_eq!(text.color, "#2174c5");
        assert_eq!(
            text.font_family,
            if preset == "rounded" {
                "rounded"
            } else if preset == "mono" {
                "mono"
            } else {
                "sans"
            }
        );
        assert_eq!(text.outlined, preset == "outlined");
        assert_eq!(text.background, None);
        assert!(!text.rounded_background);
    }

    for preset in ["box", "mono-box", "rounded-box"] {
        editor
            .execute(styled_text_request("L", preset, point, size))
            .unwrap();
        let Element::Text(text) = editor.snapshot().document.elements.last().unwrap() else {
            panic!()
        };
        assert_eq!(text.align, "center");
        assert!(text.bold);
        assert_eq!(text.base.x + text.width / 2., point.x);
        assert_eq!(text.background.as_deref(), Some("#2174c5"));
        assert_eq!(text.rounded_background, preset == "rounded-box");
        assert_eq!(
            text.font_family,
            match preset {
                "mono-box" => "mono",
                "rounded-box" => "rounded",
                _ => "sans",
            }
        );
        assert_eq!(text.color, "#ffffff");
    }

    let accepted = editor.snapshot().document.clone();
    let accepted_pixels = editor.pixels();
    editor.execute(Request::Undo).unwrap();
    editor.execute(Request::Redo).unwrap();
    assert_eq!(editor.snapshot().document, &accepted);
    assert_eq!(editor.pixels(), accepted_pixels);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 73 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, &accepted);
    assert_eq!(reopened.pixels(), accepted_pixels);
}

#[test]
fn invalid_or_unavailable_text_styles_preserve_document_pixels_redo_and_draft() {
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 74 })
        .unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 210.,
            height: 180.,
        })
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let pixels = editor.pixels();
    let manifest = data.path().join("drafts").join(&id).join("manifest.json");
    let persisted = fs::read(&manifest).unwrap();

    assert!(
        editor
            .snapshot()
            .text_style_presets
            .iter()
            .all(|preset| preset.font_family != "rounded")
    );
    for preset in ["not-a-style", "rounded", "rounded-box"] {
        let error = editor
            .execute(styled_text_request(
                "L",
                preset,
                Point { x: 41.5, y: 17.25 },
                29.75,
            ))
            .unwrap_err();
        assert!(
            error.contains(if preset == "not-a-style" {
                "Unknown"
            } else {
                "rounded"
            }),
            "{error}"
        );
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(editor.snapshot().can_redo);
        assert!(Arc::ptr_eq(&pixels, &editor.pixels()));
        assert_eq!(fs::read(&manifest).unwrap(), persisted);
    }
}

#[test]
fn typed_text_patches_fit_only_layout_changes_and_preserve_metadata_and_fixed_width() {
    let (data, id, _) = setup();
    let mut fonts = text_fonts();
    fonts.files.insert(
        "bold".into(),
        FontBytes::from_static(include_bytes!(
            "../../captures-image/tests/shaping-bold.ttf"
        )),
    );
    fonts.files.insert(
        "italic".into(),
        FontBytes::from_static(include_bytes!(
            "../../captures-image/tests/shaping-italic.ttf"
        )),
    );
    fonts
        .families
        .insert("rounded".into(), "Captures Shaping Test".into());
    let mut editor = open_text(data.path(), &id, fonts).unwrap();
    add_text(&mut editor);
    let mut document = editor.snapshot().document.clone();
    let Element::Text(label) = document.elements.last_mut().unwrap() else {
        panic!()
    };
    label.auto_width = Some(true);
    label.width = 110.;
    label.align = "right".into();
    label.base.locked = true;
    label.extra.insert("future".into(), json!({"preserve":17}));
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(edit_text_request(
            "label",
            json!({"background":"#eeeeee", "roundedBackground":true}),
        ))
        .unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!((label.base.x, label.width), (20., 110.)); // Paint-only edit must not refit.
    editor
        .execute(edit_text_request("label", json!({"text":"fi"})))
        .unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!((label.base.x, label.width), (66., 64.)); // Ligature advance36 + inset28, right edge130.
    assert!(label.base.locked && label.rounded_background);
    assert_eq!(label.extra["future"], json!({"preserve":17}));
    assert_eq!(label.background.as_deref(), Some("#eeeeee"));
    editor
        .execute(edit_text_request(
            "label",
            json!({"text":"L", "bold":true, "color":"#0000ff"}),
        ))
        .unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!((label.base.x, label.width), (38., 92.)); // Bold L advances64.
    let bold = editor.pixels();
    assert_eq!(bold.get_pixel(68, 45).0, [0, 0, 255, 255]);
    editor.execute(Request::Undo).unwrap();
    editor.execute(Request::Redo).unwrap();
    assert_eq!(bold, editor.pixels());
    editor
        .execute(edit_text_request(
            "label",
            json!({"fontFamily":"sans", "background":null, "bold":false, "italic":true}),
        ))
        .unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert!(label.background.is_none() && !label.rounded_background && label.italic);
    let mut document = editor.snapshot().document.clone();
    let Element::Text(label) = document.elements.last_mut().unwrap() else {
        panic!()
    };
    label.auto_width = None;
    label.width = 127.;
    label.base.visible = false;
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(edit_text_request(
            "label",
            json!({"text":"L L", "fontSize":40, "align":"center"}),
        ))
        .unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(label.width, 127.);
    assert_eq!(label.auto_width, None);
    assert_eq!(label.font_size, 40.);
    assert_eq!(label.align, "center");
    assert!(!label.base.visible && label.base.locked);
    assert_eq!(label.extra["future"], json!({"preserve":17}));
    for size in [8., 512.] {
        editor
            .execute(edit_text_request("label", json!({"fontSize":size})))
            .unwrap();
        let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
            panic!()
        };
        assert_eq!(label.font_size, size);
    }
    let mut document = editor.snapshot().document.clone();
    let Element::Text(label) = document.elements.last_mut().unwrap() else {
        panic!()
    };
    label.font_size = 7.5; // Legacy values remain editable without rewriting their size.
    editor.execute(Request::Commit { document }).unwrap();
    editor
        .execute(edit_text_request("label", json!({"color":"#00ff00"})))
        .unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(label.font_size, 7.5);
}

#[test]
fn rejected_text_commands_preserve_redo_frame_and_saved_draft_including_hidden_layers() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    assert!(
        editor
            .execute(create_text_request("L"))
            .unwrap_err()
            .contains("explicit font")
    );
    assert!(!editor.snapshot().can_undo);
    let mut editor = open_text(data.path(), &id, text_fonts()).unwrap();
    add_text(&mut editor);
    editor
        .execute(Request::Layer {
            id: "label".into(),
            edit: LayerEdit::Visibility { visible: false },
        })
        .unwrap();
    editor
        .execute(edit_text_request("label", json!({"color":"#0000ff"})))
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 72 })
        .unwrap();
    let before = serde_json::to_value(editor.snapshot()).unwrap();
    let frame = editor.pixels();
    let manifest = data.path().join("drafts").join(&id).join("manifest.json");
    let saved = fs::read(&manifest).unwrap();
    for patch in [
        json!({"fontFamily":"missing"}),
        json!({"text":"L".repeat(4097)}),
        json!({"fontSize":7.99}),
        json!({"fontSize":513}),
        json!({"align":"justify"}),
        json!({"color":"invalid"}),
        json!({"background":"invalid"}),
    ] {
        assert!(
            editor
                .execute(edit_text_request("label", patch.clone()))
                .is_err(),
            "{patch}"
        );
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
        assert!(Arc::ptr_eq(&frame, &editor.pixels()));
        assert_eq!(fs::read(&manifest).unwrap(), saved);
    }
    for target in ["missing", "capture-background"] {
        assert!(
            editor
                .execute(edit_text_request(target, json!({"text":"L"})))
                .is_err()
        );
        assert_eq!(serde_json::to_value(editor.snapshot()).unwrap(), before);
    }
    editor
        .execute(edit_text_request("label", json!({})))
        .unwrap();
    assert!(Arc::ptr_eq(&frame, &editor.pixels()));
    assert!(editor.snapshot().can_redo);
    assert!(
        serde_json::from_value::<Request>(
            json!({"operation":"edit_text", "id":"label", "patch":{"unknown":true}})
        )
        .is_err()
    );
    editor.execute(Request::Redo).unwrap();
    let Element::Text(label) = editor.snapshot().document.elements.last().unwrap() else {
        panic!()
    };
    assert_eq!(label.color, "#0000ff");
}

#[test]
fn bundled_font_styles_render_offline_and_preserve_bytes_and_license_on_reopen() {
    use captures_app::editor_fonts;
    let fonts = editor_fonts::bundled();
    let second = editor_fonts::bundled();
    assert_eq!(fonts.files.len(), 16);
    assert_eq!(
        fonts.files.values().map(|b| b.len()).sum::<usize>(),
        4_987_528
    );
    assert_eq!(fonts.families["rounded"], "Nunito");
    for style in ["regular", "bold", "italic", "bold-italic"] {
        assert!(
            fonts
                .files
                .contains_key(&format!("nunito-rounded-3-601-{style}"))
        );
    }
    for (id, bytes) in &fonts.files {
        assert!(bytes.as_ptr() == second.files[id].as_ptr());
    }
    assert_eq!(fonts.notices, editor_fonts::NOTICE);
    assert!(fonts.notices.contains("SIL OPEN FONT LICENSE Version 1.1"));
    assert!(
        fonts
            .notices
            .contains("Copyright 2014 The Nunito Project Authors")
    );
    assert!(fonts.notices.contains("Copyright (c) 2012 Red Hat, Inc."));
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, fonts.clone()).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 70 })
        .unwrap();
    let image_only =
        captures_history::editor_draft::load(&data.path().join("drafts"), &id, |_, id| {
            format!("draft-asset:{id}")
        })
        .unwrap()
        .unwrap();
    // Offering Text must not add bundled font bytes to image-only drafts.
    assert!(image_only.fonts.is_none());
    editor
        .execute(Request::ResizeCanvas {
            width: 640.,
            height: 360.,
        })
        .unwrap();
    editor.execute(create_text_request("Café Ω Ж")).unwrap();
    let text_id = editor
        .snapshot()
        .document
        .elements
        .last()
        .unwrap()
        .base()
        .id
        .clone();
    assert_eq!(editor.snapshot().font_families, Some(&fonts.families));
    let menu = serde_json::to_value(&editor.snapshot().font_family_options).unwrap();
    assert_eq!(
        menu,
        json!([
            {"key": "sans", "label": "Sans serif"},
            {"key": "serif", "label": "Serif"},
            {"key": "mono", "label": "Monospace"},
            {"key": "rounded", "label": "Nunito"},
        ])
    );
    assert_eq!(
        editor
            .snapshot()
            .text_style_presets
            .iter()
            .map(|preset| preset.id)
            .collect::<Vec<_>>(),
        [
            "standard",
            "rounded",
            "outlined",
            "mono",
            "box",
            "mono-box",
            "rounded-box"
        ]
    );
    let mut frames = Vec::new();
    for family in ["sans", "serif", "mono", "rounded"] {
        for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
            editor
                .execute(edit_text_request(
                    &text_id,
                    json!({"fontFamily":family,"bold":bold,"italic":italic}),
                ))
                .unwrap();
            let frame = editor.pixels();
            assert!(
                frames
                    .iter()
                    .all(|previous: &Arc<RgbaImage>| **previous != *frame)
            );
            frames.push(frame);
        }
    }
    let accepted = editor.pixels();
    let encoded = editor.encode_export(png_export_options()).unwrap();
    assert_eq!(
        image::load_from_memory(&encoded).unwrap().to_rgba8(),
        *accepted
    );
    // Nunito's pinned revision covers representative Latin, Greek and Cyrillic,
    // but unlike Liberation Sans it lacks Greek lambda: like a browser, the
    // glyph falls back, first to the other pinned faces (Sans first).
    editor
        .execute(edit_text_request(
            &text_id,
            json!({"fontFamily":"sans","bold":true,"italic":true,"text":"λ"}),
        ))
        .unwrap();
    let sans_lambda = editor.pixels();
    editor
        .execute(edit_text_request(&text_id, json!({"fontFamily":"rounded"})))
        .unwrap();
    assert_eq!(editor.pixels(), sans_lambda);
    editor
        .execute(edit_text_request(&text_id, json!({"text":"Café Ω Ж"})))
        .unwrap();
    assert_eq!(editor.pixels(), accepted);
    // No bundled face has CJK; with no platform fallback it draws the
    // missing-glyph box instead of failing.
    editor
        .execute(edit_text_request(&text_id, json!({"text":"雪"})))
        .unwrap();
    assert_ne!(editor.pixels(), accepted);
    editor
        .execute(edit_text_request(&text_id, json!({"text":"Café Ω Ж"})))
        .unwrap();
    assert_eq!(editor.pixels(), accepted);
    editor
        .execute(Request::SaveDraft { updated_at_ms: 73 })
        .unwrap();
    let saved = captures_history::editor_draft::load(&data.path().join("drafts"), &id, |_, id| {
        format!("draft-asset:{id}")
    })
    .unwrap()
    .unwrap();
    assert_eq!(saved.fonts, Some(fonts));
    // A different host's supplied defaults cannot change the persisted text.
    let reopened = open_text(data.path(), &id, text_fonts()).unwrap();
    assert_eq!(reopened.pixels(), accepted);
    assert_eq!(
        reopened.encode_export(png_export_options()).unwrap(),
        encoded
    );
}

#[test]
fn older_sans_only_drafts_pin_a_bundled_family_when_text_first_uses_it() {
    let bundled = captures_app::editor_fonts::bundled();
    let mut legacy = bundled.clone();
    legacy.families.retain(|key, _| key == "sans");
    legacy
        .files
        .retain(|key, _| key.starts_with("liberation-sans-"));
    assert_eq!(legacy.files.len(), 4);
    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, legacy.clone()).unwrap();
    editor
        .execute(Request::ResizeCanvas {
            width: 640.,
            height: 200.,
        })
        .unwrap();
    editor.execute(create_text_request("Pinned text")).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 75 })
        .unwrap();
    let accepted = editor.pixels();
    // Without host defaults there is nothing to pin.
    let alone = open_text(data.path(), &id, legacy.clone()).unwrap();
    assert_eq!(alone.snapshot().font_families, Some(&legacy.families));

    // Shipping offers all four families on every document; so does the draft.
    let mut reopened = open_text(data.path(), &id, bundled.clone()).unwrap();
    assert_eq!(reopened.snapshot().font_families, Some(&bundled.families));
    assert_eq!(
        serde_json::to_value(&reopened.snapshot().font_family_options).unwrap(),
        json!([
            {"key": "sans", "label": "Sans serif"},
            {"key": "serif", "label": "Serif"},
            {"key": "mono", "label": "Monospace"},
            {"key": "rounded", "label": "Nunito"},
        ])
    );
    assert_eq!(reopened.snapshot().text_style_presets.len(), 7);
    assert_eq!(reopened.pixels(), accepted);
    assert!(!reopened.snapshot().unsaved_changes);
    // Offering families does not pin them.
    reopened
        .execute(Request::SaveDraft { updated_at_ms: 76 })
        .unwrap();
    let load_fonts = || {
        captures_history::editor_draft::load(&data.path().join("drafts"), &id, |_, id| {
            format!("draft-asset:{id}")
        })
        .unwrap()
        .unwrap()
        .fonts
        .unwrap()
    };
    assert_eq!(load_fonts(), legacy);

    let text_id = reopened
        .snapshot()
        .document
        .elements
        .last()
        .unwrap()
        .base()
        .id
        .clone();
    reopened
        .execute(edit_text_request(&text_id, json!({"fontFamily":"serif"})))
        .unwrap();
    assert_ne!(reopened.pixels(), accepted);
    let serif = reopened.pixels();
    // Rounded Box placement pins Nunito the same way, not its requested sans.
    reopened
        .execute(styled_text_request(
            "Rounded Box",
            "rounded-box",
            Point { x: 300., y: 150. },
            24.,
        ))
        .unwrap();
    reopened.execute(Request::Undo).unwrap();
    assert_eq!(reopened.pixels(), serif);
    reopened
        .execute(Request::SaveDraft { updated_at_ms: 77 })
        .unwrap();
    let saved = load_fonts();
    let mut expected = bundled.clone();
    expected.families.remove("mono");
    expected
        .files
        .retain(|key, _| !key.starts_with("liberation-mono-"));
    assert_eq!(saved, expected);

    // The pinned families now reopen without host help, pixel for pixel.
    let pinned = open_text(data.path(), &id, text_fonts()).unwrap();
    assert_eq!(pinned.pixels(), serif);
    assert_eq!(pinned.snapshot().font_families, Some(&expected.families));
}

#[test]
fn prior_liberation_draft_keeps_its_font_map_notice_and_export_after_rounded_is_bundled() {
    let mut prior = captures_app::editor_fonts::bundled();
    prior.families.remove("rounded");
    prior.files.retain(|id, _| id.starts_with("liberation-"));
    prior.notices = include_str!("../fonts/liberation/LICENSE").into();
    assert_eq!(prior.files.len(), 12);

    let (data, id, _) = setup();
    let mut editor = open_text(data.path(), &id, prior.clone()).unwrap();
    editor.execute(create_text_request("Pinned Ωé")).unwrap();
    let pixels = editor.pixels();
    let encoded = editor.encode_export(png_export_options()).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 77 })
        .unwrap();
    let saved = captures_history::editor_draft::load(&data.path().join("drafts"), &id, |_, id| {
        format!("draft-asset:{id}")
    })
    .unwrap()
    .unwrap();
    assert_eq!(saved.fonts, Some(prior.clone()));

    let bundled = captures_app::editor_fonts::bundled();
    let mut reopened = open_text(data.path(), &id, bundled.clone()).unwrap();
    // Rounded is offered, but nothing is pinned until text uses it.
    assert_eq!(reopened.snapshot().font_families, Some(&bundled.families));
    assert_eq!(reopened.snapshot().text_style_presets.len(), 7);
    assert_eq!(reopened.pixels(), pixels);
    assert_eq!(
        reopened.encode_export(png_export_options()).unwrap(),
        encoded
    );
    let text_id = reopened
        .snapshot()
        .document
        .elements
        .last()
        .unwrap()
        .base()
        .id
        .clone();
    reopened
        .execute(edit_text_request(&text_id, json!({"fontFamily":"rounded"})))
        .unwrap();
    reopened
        .execute(Request::SaveDraft { updated_at_ms: 78 })
        .unwrap();
    // Pinning Rounded completes the bundle, license notices included.
    let saved = captures_history::editor_draft::load(&data.path().join("drafts"), &id, |_, id| {
        format!("draft-asset:{id}")
    })
    .unwrap()
    .unwrap();
    assert_eq!(saved.fonts, Some(bundled));
}

#[test]
fn curve_and_expand_canvas_are_single_undo_steps_that_round_trip_drafts() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(
            serde_json::from_value(json!({
                "operation": "create_open_shape", "shape": "line",
                "start": {"x": 1.0, "y": 1.0}, "end": {"x": 12.0, "y": 2.0},
            }))
            .unwrap(),
        )
        .unwrap();
    let line = editor.snapshot().document.elements[1].base().id.clone();
    let snapshot = editor.snapshot();
    let handles = &snapshot.curve_handles[line.as_str()];
    assert_eq!((handles.starters.len(), handles.slider), (3, true));
    // The line hangs past the 7px canvas: an idle Expand canvas preview.
    let preview = &snapshot.canvas_expand[line.as_str()];
    assert!(
        preview
            .edges
            .contains(&captures_app::editor_canvas::CanvasEdge::Right)
    );
    let json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        json["curve_handles"][&line]["straighten_label"],
        "Straighten line"
    );
    assert!(json["canvas_expand"][&line]["anchor"]["x"].is_number());
    let undo_before = editor.snapshot().can_undo;
    assert!(undo_before);

    let curve = |edit: serde_json::Value| {
        serde_json::from_value::<Request>(json!({
            "operation": "layer", "id": line, "edit": {"action": "curve", "edit": edit},
        }))
        .unwrap()
    };
    editor
        .execute(curve(json!({"kind": "bend", "bend": 0.5})))
        .unwrap();
    let curved = editor.snapshot().document.clone();
    let Element::Shape(shape) = &curved.elements[1] else {
        panic!("line layer")
    };
    assert_eq!(shape.controls.len(), 1);
    editor
        .execute(
            serde_json::from_value(json!({
                "operation": "layer", "id": line, "edit": {"action": "expand_canvas"},
            }))
            .unwrap(),
        )
        .unwrap();
    let expanded = editor.snapshot().document.clone();
    assert!(expanded.width > 7.);
    assert!(editor.snapshot().canvas_expand.is_empty());
    assert_eq!(
        (
            editor.pixels().width() as f64,
            editor.pixels().height() as f64
        ),
        (expanded.width, expanded.height)
    );
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &curved);
    editor.execute(Request::Redo).unwrap();
    editor
        .execute(Request::SaveDraft { updated_at_ms: 41 })
        .unwrap();
    let reopened = open(data.path(), &id).unwrap();
    assert_eq!(reopened.snapshot().document, &expanded);
    assert_eq!(reopened.pixels(), editor.pixels());
    let mut reopened = reopened;
    reopened
        .execute(curve(json!({"kind": "straighten"})))
        .unwrap();
    let Element::Shape(shape) = &reopened.snapshot().document.elements[1] else {
        panic!("line layer")
    };
    assert!(shape.controls.is_empty());
}

#[test]
fn drop_guides_place_imports_where_the_guide_shows() {
    use captures_app::editor_session::{ImportPlacement, image_drop_guide};
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let document = editor.snapshot().document.clone();
    let default = image_drop_guide(&document, None, None);
    assert_eq!(
        (default.placement, default.label),
        (ImportPlacement::Bottom, "Place below")
    );
    assert_eq!(default.point, Point { x: 3.5, y: 3. });
    let top = image_drop_guide(&document, None, Some(Point { x: 3.5, y: 0.1 }));
    assert_eq!(
        (top.placement, top.label),
        (ImportPlacement::Top, "Place above")
    );
    assert_eq!(
        top.target,
        Rect {
            x: 0.,
            y: 0.,
            width: 7.,
            height: 3.
        }
    );
    let before = editor.snapshot().document.clone();
    let id = editor
        .import_image(ImportImage {
            pixels: RgbaImage::from_pixel(4, 2, image::Rgba([1, 2, 3, 255])),
            name: "dropped.png".into(),
            selected_id: None,
            point: Some(top.point),
        })
        .unwrap();
    let document = editor.snapshot().document.clone();
    let imported = document
        .elements
        .iter()
        .find(|element| element.base().id == id)
        .unwrap();
    // Placed above the capture: fully outside, so the canvas grows once.
    assert_eq!(document.height, 5.);
    assert_eq!(imported.base().y, 0.);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(editor.snapshot().document, &before);
    for path in [
        "a.JPG", "a.gif", "a.GIF", "a.bmp", "a.BMP", "a.svg", "a.SVG",
    ] {
        assert!(captures_app::editor_session::is_supported_image_path(
            Path::new(path)
        ));
    }
    assert!(!captures_app::editor_session::is_supported_image_path(
        Path::new("notes.txt")
    ));
}

#[test]
fn live_edits_with_one_key_fold_into_one_undo_step_until_another_edit() {
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let layer = editor.snapshot().document.elements[0].base().id.clone();
    editor
        .execute(Request::Layer {
            id: layer.clone(),
            edit: LayerEdit::Lock { locked: false },
        })
        .unwrap();
    let live = |key: &str, edit: serde_json::Value| {
        serde_json::from_value::<Request>(json!({
            "operation": "live", "key": key,
            "request": {"operation": "layer", "id": layer, "edit": edit},
        }))
        .unwrap()
    };
    let x = |editor: &EditorSession| editor.snapshot().document.elements[0].base().x;
    for value in [1., 12., 123.] {
        editor
            .execute(live("x:1", json!({"action": "geometry", "x": value})))
            .unwrap();
    }
    assert_eq!(x(&editor), 123.);
    // A different field starts its own step.
    editor
        .execute(live("width:1", json!({"action": "geometry", "width": 14.})))
        .unwrap();
    let Element::Image(image) = &editor.snapshot().document.elements[0] else {
        panic!("image layer");
    };
    assert_eq!((image.width, image.height), (14., 6.));
    editor.execute(Request::Undo).unwrap();
    assert_eq!(x(&editor), 123.);
    editor.execute(Request::Undo).unwrap();
    assert_eq!(x(&editor), 0., "the whole X burst is one undo step");
    // Redo ends the burst: a later edit with the same key is a new step.
    editor.execute(Request::Redo).unwrap();
    editor
        .execute(live("x:1", json!({"action": "geometry", "x": 5.})))
        .unwrap();
    editor.execute(Request::Undo).unwrap();
    assert_eq!(x(&editor), 123.);
    // Blend and arrange are ordinary layer edits.
    editor
        .execute(
            serde_json::from_value(json!({"operation": "layer", "id": layer,
            "edit": {"action": "blend_mode", "blend_mode": "multiply"}}))
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        editor.snapshot().document.elements[0].base().blend_mode,
        "multiply"
    );
    assert!(
        editor
            .execute(
                serde_json::from_value(json!({"operation": "layer", "id": layer,
                "edit": {"action": "blend_mode", "blend_mode": "hue"}}))
                .unwrap()
            )
            .is_err()
    );
    assert!(
        editor
            .execute(
                serde_json::from_value(json!({"operation": "live", "key": "k",
                "request": {"operation": "undo"}}))
                .unwrap()
            )
            .is_err(),
        "only layer and text edits can be live"
    );
    editor.refresh_layer_thumbnails();
    let snapshot = serde_json::to_value(editor.snapshot()).unwrap();
    assert!(
        snapshot["layer_thumbnails"][&layer]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    assert!(editor.layer_thumbnail(&layer).is_some());
}

#[test]
fn draft_autosave_debounces_each_edit_and_flushes_on_close() {
    use captures_app::editor_session::DraftAutosave;
    use std::time::{Duration, Instant};

    assert_eq!(DraftAutosave::DELAY, Duration::from_millis(700));
    let start = Instant::now();
    let mut autosave = DraftAutosave::default();
    assert!(!autosave.take_due(start + Duration::from_secs(5)));
    autosave.edited(start);
    assert!(!autosave.take_due(start + Duration::from_millis(699)));
    // Every edit restarts shipping's 700 ms timer.
    autosave.edited(start + Duration::from_millis(500));
    assert!(!autosave.take_due(start + Duration::from_millis(1100)));
    assert_eq!(
        autosave.deadline(),
        Some(start + Duration::from_millis(1200))
    );
    assert!(autosave.take_due(start + Duration::from_millis(1200)));
    assert!(
        !autosave.take_due(start + Duration::from_millis(1300)),
        "once"
    );
    // Close flushes a pending save or any unsaved change, without asking.
    assert!(!autosave.take_flush(false));
    assert!(autosave.take_flush(true));
    autosave.edited(start);
    assert!(autosave.take_flush(false));
    assert_eq!(autosave.deadline(), None);
    autosave.edited(start);
    autosave.cancel();
    assert!(!autosave.take_due(start + Duration::from_secs(5)));
}

#[test]
fn a_preview_drag_carries_autosaved_edits_until_they_are_undone() {
    let (data, id, original) = setup();
    let history = data.path().join("history");
    let mut editor = EditorSession::open(OpenRequest {
        history_root: history.clone(),
        // Where every native host keeps drafts, beside the History root.
        drafts_root: data.path().join("editor-drafts"),
        artifact_id: id.clone(),
        source_artifact_id: None,
    })
    .unwrap();
    let dragged = |history: &Path| {
        image::open(captures_app::preview_drag::prepare(history, &id).unwrap())
            .unwrap()
            .to_rgba8()
    };
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 1 })
        .unwrap();
    let edited = editor.pixels();
    assert_eq!(edited.dimensions(), (4, 2));
    assert_eq!(dragged(&history), *edited);

    editor.execute(Request::Undo).unwrap();
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 2 })
        .unwrap();
    assert_eq!(dragged(&history), original);
}

#[test]
fn autosaved_render_is_the_current_frame_whichever_frame_the_host_estimated() {
    use captures_app::editor_export::estimate_export_arc;
    use captures_image::{ExportFormat, ExportOptions, ExportQuality, ExportSize, PngOptions};
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let preserve = ExportOptions {
        format: ExportFormat::Png,
        quality: ExportQuality::Preserve,
        quality_value: 85,
        max_size_bytes: None,
        png: PngOptions::default(),
        size: ExportSize::Original,
    };
    let render = || {
        let path = captures_history::editor_draft::render_path(&data.path().join("drafts"), &id);
        fs::read(path.unwrap()).unwrap()
    };
    let rectangle = |x: u32| -> Request {
        serde_json::from_value(json!({
            "operation": "create_closed_shape",
            "shape": "rectangle",
            "start": {"x": x, "y": 0},
            "end": {"x": x + 1, "y": 1},
        }))
        .unwrap()
    };

    // A frame estimated before the last edit must not become its render.
    let stale = editor.pixels();
    estimate_export_arc(&stale, preserve, None).unwrap();
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 1 })
        .unwrap();
    assert_ne!(editor.pixels(), stale);
    assert_eq!(
        render(),
        captures_history::encode_png(&editor.pixels()).unwrap()
    );

    // Preserve and Compress estimates of the frame autosaved next agree with
    // its render, byte for byte.
    for (stamp, quality) in [(2, ExportQuality::Preserve), (3, ExportQuality::Compress)] {
        editor.execute(rectangle(stamp as u32 - 2)).unwrap();
        let frame = editor.pixels();
        let options = ExportOptions {
            quality,
            ..preserve
        };
        let estimate = estimate_export_arc(&frame, options, None).unwrap();
        editor
            .execute(Request::AutosaveDraft {
                updated_at_ms: stamp,
            })
            .unwrap();
        let png = captures_history::encode_png(&frame).unwrap();
        assert_eq!(render(), png, "{quality:?}");
        let lossless = match quality {
            ExportQuality::Preserve => estimate.bytes,
            _ => estimate.baseline_bytes.unwrap(),
        };
        assert_eq!(lossless, png.len() as u64, "{quality:?}");
    }
}

#[test]
fn save_and_copy_write_a_fresh_encode_whichever_frame_and_options_were_estimated() {
    use captures_app::{
        compression_compare::{encode_after_and_estimate, encode_arc},
        editor_export::{SavePlan, estimate_export_arc, publish},
    };
    use captures_image::{ExportFormat, ExportOptions, ExportQuality, ExportSize, PngOptions};
    let (data, id, _) = setup();
    let mut editor = open(data.path(), &id).unwrap();
    let compress = ExportOptions {
        format: ExportFormat::Png,
        quality: ExportQuality::Compress,
        quality_value: 85,
        max_size_bytes: None,
        png: PngOptions::default(),
        size: ExportSize::Original,
    };
    let jpeg = ExportOptions {
        format: ExportFormat::Jpeg,
        ..compress
    };
    let half = ExportOptions {
        size: ExportSize::Percent { percent: 50 },
        ..compress
    };
    let fresh = |editor: &EditorSession, options| {
        captures_image::encode_export(&editor.pixels(), options).unwrap()
    };
    let save = |editor: &EditorSession, name: &str, options| {
        let path = data.path().join(name);
        publish(
            &data.path().join("history"),
            &editor.pixels(),
            &SavePlan::NewFile { path: path.clone() },
            options,
            CaptureMode::Region,
        )
        .unwrap();
        fs::read(path).unwrap()
    };

    // An estimate of the frame before the last edit.
    estimate_export_arc(&editor.pixels(), compress, None).unwrap();
    editor.execute(crop()).unwrap();
    assert_eq!(
        editor.encode_export(compress).unwrap(),
        fresh(&editor, compress)
    );
    assert_eq!(save(&editor, "a.png", compress), fresh(&editor, compress));

    // An estimate of this frame with other options.
    estimate_export_arc(&editor.pixels(), compress, None).unwrap();
    assert_eq!(
        encode_arc(&editor.pixels(), jpeg).unwrap(),
        fresh(&editor, jpeg)
    );
    assert_eq!(editor.encode_export(jpeg).unwrap(), fresh(&editor, jpeg));
    assert_eq!(save(&editor, "b.jpg", jpeg), fresh(&editor, jpeg));

    // Estimates of this frame with these options, plain or compared, and
    // at another output size.
    let estimate = estimate_export_arc(&editor.pixels(), compress, None).unwrap();
    assert_eq!(
        editor.encode_export(compress).unwrap(),
        fresh(&editor, compress)
    );
    let compared = encode_arc(&editor.pixels(), compress).unwrap();
    assert_eq!(compared, fresh(&editor, compress));
    let saved = save(&editor, "c.png", compress);
    assert_eq!(saved, fresh(&editor, compress));
    assert_eq!(estimate.bytes, saved.len() as u64);
    let (_, estimate) = encode_after_and_estimate(&editor.pixels(), jpeg).unwrap();
    assert_eq!(editor.encode_export(jpeg).unwrap(), fresh(&editor, jpeg));
    assert_eq!(estimate.bytes, fresh(&editor, jpeg).len() as u64);
    let estimate = estimate_export_arc(&editor.pixels(), half, None).unwrap();
    let saved = save(&editor, "d.png", half);
    assert_eq!(saved, fresh(&editor, half));
    assert_eq!(estimate.bytes, saved.len() as u64);
}

#[test]
fn autosave_writes_only_new_images_and_drops_a_draft_back_at_the_capture() {
    let (data, id, original) = setup();
    let folder = data.path().join("drafts").join(&id);
    let mut editor = open(data.path(), &id).unwrap();
    editor
        .execute(Request::SetBackground {
            color: Some("#123456".into()),
        })
        .unwrap();
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 1 })
        .unwrap();
    assert!(editor.snapshot().has_draft && !editor.snapshot().unsaved_changes);
    let asset = fs::read_dir(folder.join("assets"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let written = fs::metadata(&asset).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 2 })
        .unwrap();
    // The capture's PNG is already in the draft; only the manifest changes.
    assert_eq!(fs::metadata(&asset).unwrap().modified().unwrap(), written);
    let cropped = editor.snapshot().document.clone();
    assert_eq!(
        open(data.path(), &id).unwrap().snapshot().document,
        &cropped
    );

    // A missing image is resent in full rather than failing the autosave.
    fs::remove_file(&asset).unwrap();
    editor
        .execute(Request::SetBackground { color: None })
        .unwrap();
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 3 })
        .unwrap();
    assert!(asset.exists());

    // Undoing back to the unedited capture removes the draft, as in shipping.
    for _ in 0..3 {
        editor.execute(Request::Undo).unwrap();
    }
    assert!(editor.snapshot().unsaved_changes);
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 4 })
        .unwrap();
    assert!(!folder.exists());
    assert!(!editor.snapshot().has_draft && !editor.snapshot().unsaved_changes);
    let reopened = open(data.path(), &id).unwrap();
    assert!(!reopened.snapshot().has_draft);
    assert_eq!(reopened.pixels().as_ref(), &original);

    // A draft restored at open is kept even when autosaved unchanged.
    editor.execute(crop()).unwrap();
    editor
        .execute(Request::AutosaveDraft { updated_at_ms: 5 })
        .unwrap();
    drop(editor);
    let mut restored = open(data.path(), &id).unwrap();
    restored
        .execute(Request::AutosaveDraft { updated_at_ms: 6 })
        .unwrap();
    assert!(restored.snapshot().has_draft && folder.exists());
}

#[test]
fn new_text_fully_off_canvas_grows_the_canvas_like_shipping() {
    let (data, id, _) = setup();
    let mut editor = EditorSession::open_with_font_fallback(
        OpenRequest {
            history_root: data.path().join("history"),
            drafts_root: data.path().join("drafts"),
            artifact_id: id,
            source_artifact_id: None,
        },
        Some(captures_app::editor_fonts::bundled()),
        PlatformFonts::None,
    )
    .unwrap();
    let text = |x: f64, y: f64| -> Request {
        serde_json::from_value(json!({
            "operation": "create_text",
            "point": {"x": x, "y": y}, "text": "Off", "fontSize": 24,
            "fontFamily": "sans", "color": "#ffffff"
        }))
        .unwrap()
    };
    // Hanging over an edge keeps the 7 × 3 canvas: Expand canvas offers it.
    editor.execute(text(2., 1.)).unwrap();
    let document = editor.snapshot().document;
    assert_eq!((document.width, document.height), (7., 3.));
    // Entirely above and left of it, the canvas grows around the label and
    // shifts the screenshot so the label lands at the new origin.
    editor.execute(text(-400., -300.)).unwrap();
    let document = editor.snapshot().document;
    let Element::Text(label) = document.elements.last().unwrap() else {
        panic!("the new label is on top")
    };
    let screenshot = document.elements[0].base();
    assert!(label.base.x >= 0. && label.base.y >= 0.);
    assert!(screenshot.x >= 300. && screenshot.y >= 200.);
    assert!(document.width >= screenshot.x + 7. && document.height >= screenshot.y + 3.);
    // One undo step removes the label and the growth together.
    editor.execute(Request::Undo).unwrap();
    let document = editor.snapshot().document;
    assert_eq!((document.width, document.height), (7., 3.));
}

#[test]
fn new_text_takes_the_drawing_defaults_shadow_like_shipping() {
    use captures_app::editor_session::{TextCreate, new_text_element};
    let create = |extra: serde_json::Value| -> TextCreate {
        let mut value = json!({
            "point":{"x":100,"y":20}, "text":"", "fontSize":50,
            "fontFamily":"sans", "color":"#ff0000", "stylePreset":"box"
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    };
    // Untouched defaults leave the shadow unset.
    let plain = new_text_element("a".into(), &create(json!({}))).unwrap();
    assert_eq!((plain.drop_shadow, plain.drop_shadow_style), (None, None));
    // An enabled default shadow scales from type size until customized.
    let enabled = new_text_element("b".into(), &create(json!({"dropShadow":true}))).unwrap();
    assert_eq!(enabled.drop_shadow, Some(true));
    assert_eq!(enabled.drop_shadow_style, None);
    let shadow = captures_app::editor_text::shadow_style(&enabled, enabled.font_size)
        .resolved_drop_shadow_style();
    assert_eq!((shadow.blur, shadow.offset_y), (9.35, 4.));
    // A custom style survives (clamped by the shared resolver), even while off.
    let custom = new_text_element(
        "c".into(),
        &create(json!({"dropShadow":false, "dropShadowStyle":{
            "color":"#123456", "opacity":250, "blur":12, "offsetX":-3, "offsetY":5
        }})),
    )
    .unwrap();
    assert_eq!(custom.drop_shadow, Some(false));
    let style = custom.drop_shadow_style.unwrap();
    assert_eq!(
        (
            style.color.as_str(),
            style.opacity,
            style.blur,
            style.offset_x,
            style.offset_y
        ),
        ("#123456", 100., 12., -3., 5.)
    );
    // The inspector shows the text-scaled defaults for the shared drawing style.
    let defaults = captures_app::editor::ElementStyle {
        drop_shadow: Some(true),
        ..Default::default()
    };
    let text = captures_app::editor_text::new_text_shadow_style(&defaults, 50.);
    assert_eq!(text.stroke_width, 11.);
    assert_eq!(text.resolved_drop_shadow_style().blur, 9.35);
    assert_eq!(
        captures_app::editor_text::drop_shadow_reference_size(8.),
        4.
    );
}

#[test]
fn brush_preview_damage_bounds_every_change() {
    let data = tempfile::tempdir().unwrap();
    let source = RgbaImage::from_fn(240, 160, |x, y| {
        Rgba([(x * 3 % 256) as u8, (y * 5 % 256) as u8, 90, 255])
    });
    let capture = captures_app::persist_screenshot(
        &data.path().join("history"),
        &source,
        CaptureMode::Region,
    )
    .unwrap();
    let mut editor = EditorSession::open_with_fonts(
        OpenRequest {
            history_root: data.path().join("history"),
            drafts_root: data.path().join("drafts"),
            artifact_id: capture.entry.id.clone(),
            source_artifact_id: None,
        },
        Some(captures_app::editor_fonts::bundled()),
    )
    .unwrap();
    let stroke: Vec<(f64, f64)> = (0..10)
        .map(|i| (30. + f64::from(i) * 17.5, 40. + f64::from(i % 4) * 11.25))
        .collect();
    let brush = |points: &[(f64, f64)]| -> Request {
        serde_json::from_value(json!({
            "operation": "paint_image_background", "mode": "erase", "size": 16, "softness": 40,
            "points": points.iter().map(|(x, y)| json!({"x": x, "y": y})).collect::<Vec<_>>(),
        }))
        .unwrap()
    };
    let first = editor
        .preview_drawing_with_geometry(brush(&stroke[..1]))
        .unwrap();
    assert!(
        first.damage.is_none(),
        "a stroke's first preview renders everything"
    );
    // Holding the previous frame forces a copy; the claim must hold either way.
    let mut previous = first.pixels;
    for n in 2..=stroke.len() {
        let frame = editor
            .preview_drawing_with_geometry(brush(&stroke[..n]))
            .unwrap();
        let damage = frame.damage.expect("a growing stroke reports its damage");
        assert!(
            std::sync::Weak::ptr_eq(&damage.since, &Arc::downgrade(&previous)),
            "preview {n} is relative to the frame before it"
        );
        assert!(!Arc::ptr_eq(&frame.pixels, &previous));
        let (x, y, w, h) = damage.rect;
        assert!(x + w <= 240 && y + h <= 160);
        for (px, py, pixel) in frame.pixels.enumerate_pixels() {
            if px >= x && px < x + w && py >= y && py < y + h {
                continue;
            }
            assert_eq!(
                pixel,
                previous.get_pixel(px, py),
                "preview {n} changed ({px}, {py}) outside {:?}",
                damage.rect
            );
        }
        previous = frame.pixels;
    }
}

#[test]
fn incremental_brush_previews_equal_full_renders() {
    let data = tempfile::tempdir().unwrap();
    let source = RgbaImage::from_fn(400, 300, |x, y| {
        Rgba([
            (x * 7 % 256) as u8,
            (y * 5 % 256) as u8,
            ((x ^ y) % 256) as u8,
            255,
        ])
    });
    let capture = captures_app::persist_screenshot(
        &data.path().join("history"),
        &source,
        CaptureMode::Region,
    )
    .unwrap();
    let open = || {
        EditorSession::open_with_fonts(
            OpenRequest {
                history_root: data.path().join("history"),
                drafts_root: data.path().join("drafts"),
                artifact_id: capture.entry.id.clone(),
                source_artifact_id: None,
            },
            Some(captures_app::editor_fonts::bundled()),
        )
        .unwrap()
    };
    // The image at `placement` (x, y, width, height), under a shadowed
    // rotated shape, a freehand path and a shadowed label. The stroke
    // crosses the shape, where previews render everything, and then runs
    // where only the image paints, where they render just the stroke's area.
    let decorate = |editor: &mut EditorSession, (x, y, width, height): (f64, f64, f64, f64)| {
        let mut document = editor.snapshot().document.clone();
        let Element::Image(image) = &mut document.elements[0] else {
            panic!()
        };
        image.base.x = x;
        image.base.y = y;
        image.width = width;
        image.height = height;
        let mut document = serde_json::to_value(document).unwrap();
        let elements = document["elements"].as_array_mut().unwrap();
        elements.push(
            json!({"id":"shape","kind":"shape","shape":"rectangle","x":120.4,"y":90.7,
            "endX":210.2,"endY":150.9,"controls":[],"rotation":0.3,"locked":false,"visible":true,
            "opacity":80,"blendMode":"source-over","style":{"color":"#ff3b5c","fill":"#2d9cff",
            "strokeWidth":6,"dropShadow":true,"dropShadowStyle":{"color":"#000000","opacity":60,
            "blur":9,"offsetX":4,"offsetY":7}}}),
        );
        elements.push(
            json!({"id":"path","kind":"path","points":[{"x":60.3,"y":200.1},
            {"x":140.6,"y":180.2},{"x":220.8,"y":230.9}],"x":0,"y":0,"locked":false,"visible":true,
            "opacity":100,"blendMode":"source-over","style":{"color":"#36c96b","fill":null,
            "strokeWidth":5}}),
        );
        elements.push(
            json!({"id":"label","kind":"text","x":150.5,"y":40.25,"text":"Brush",
            "fontSize":28,"width":160,"autoWidth":true,"fontFamily":"rounded","bold":true,
            "italic":false,"align":"left","color":"#ffffff","background":"#111318",
            "roundedBackground":true,"outlined":false,"dropShadow":true,"locked":false,
            "visible":true,"opacity":100,"blendMode":"source-over"}),
        );
        editor
            .execute(Request::Commit {
                document: serde_json::from_value(document).unwrap(),
            })
            .unwrap();
    };
    let stroke: Vec<(f64, f64)> = (0..6)
        .map(|i| (100. + f64::from(i) * 12.5, 120. + f64::from(i % 5) * 9.25))
        .chain((0..12).map(|i| (262. + f64::from(i) * 9.75, 268. + f64::from(i % 3) * 8.5)))
        .collect();
    let sized = |points: &[(f64, f64)], mode: &str, size: f64| -> Request {
        serde_json::from_value(json!({
            "operation": "paint_image_background", "mode": mode, "size": size, "softness": 35,
            "points": points.iter().map(|(x, y)| json!({"x": x, "y": y})).collect::<Vec<_>>(),
        }))
        .unwrap()
    };
    let brush = |points: &[(f64, f64)], mode: &str| sized(points, mode, 14.);
    // Whole-pixel placements and a fractional offset at natural size sample
    // the same source pixels exactly. When only the stroke's area renders, a
    // scaled image's bilinear weights come from an origin moved by whole
    // pixels; f32 rounds them a little differently, so a channel may land one
    // premultiplied level away (more once divided by a low erased alpha).
    for (placement, exact) in [
        ((0., 0., 400., 300.), true),
        ((7., -3., 400., 300.), true),
        ((3.25, -1.5, 400., 300.), true),
        ((3.25, -1.5, 390., 292.5), false),
    ] {
        let mut editor = open();
        decorate(&mut editor, placement);
        let mut fresh = open();
        decorate(&mut fresh, placement);
        for mode in ["erase", "restore"] {
            // Hold each preview until the next one replaces it, as hosts do,
            // so previews paint into earlier, released frames.
            let mut shown = None;
            for n in 1..=stroke.len() {
                let incremental =
                    &**shown.insert(editor.preview_drawing(brush(&stroke[..n], mode)).unwrap());
                // Every preview extends the retained stroke; full renders
                // to compare with are slow, so check every third and the last.
                if n % 3 != 0 && n != stroke.len() {
                    continue;
                }
                // Another brush in between drops `fresh`'s retained stroke,
                // so it renders the whole stroke and frame.
                fresh
                    .preview_drawing(sized(&stroke[..n], mode, 9.))
                    .unwrap();
                let full = fresh.preview_drawing(brush(&stroke[..n], mode)).unwrap();
                if exact {
                    assert!(
                        *incremental == *full,
                        "{placement:?} {mode} preview {n} differs"
                    );
                    continue;
                }
                for (a, b) in incremental.pixels().zip(full.pixels()) {
                    let premultiplied =
                        |p: &Rgba<u8>, c: usize| f64::from(p[c]) * f64::from(p[3]) / 255.;
                    assert!(
                        a[3].abs_diff(b[3]) <= 1
                            && (0..3).all(|c| {
                                (premultiplied(a, c) - premultiplied(b, c)).abs() <= 1.5
                            }),
                        "{placement:?} {mode} preview {n}: {a:?} vs {b:?}"
                    );
                }
            }
            editor.execute(brush(&stroke, mode)).unwrap();
            fresh.execute(brush(&stroke, mode)).unwrap();
            assert!(
                *editor.pixels() == *fresh.pixels(),
                "{placement:?} {mode} commit differs"
            );
        }
    }
}

#[test]
fn incremental_gesture_previews_match_full_render_pixel_for_pixel() {
    use captures_app::{
        editor::{
            ClosedShapeCreate, ClosedShapeKind, ElementStyle, FreehandPathCreate, OpenShapeCreate,
            OpenShapeKind, ResizeHandle,
        },
        editor_canvas::{CurveEdit, CurveHandle},
        editor_session::TextCreate,
    };

    let data = tempfile::tempdir().unwrap();
    let image = RgbaImage::from_fn(480, 320, |x, y| {
        Rgba([
            ((x * 3) % 256) as u8,
            ((y * 5) % 256) as u8,
            (((x + y) * 2) % 256) as u8,
            255,
        ])
    });
    let capture =
        captures_app::persist_screenshot(&data.path().join("history"), &image, CaptureMode::Region)
            .unwrap();
    let open = || {
        EditorSession::open_with_font_fallback(
            OpenRequest {
                drafts_root: data.path().join("editor-drafts"),
                history_root: data.path().join("history"),
                artifact_id: capture.entry.id.clone(),
                source_artifact_id: None,
            },
            Some(captures_app::editor_fonts::bundled()),
            PlatformFonts::None,
        )
        .unwrap()
    };
    let mut editor = open();
    let mut reference = open();

    // Add a shadowed rectangle, a curved arrow, a shadowed text layer, and a
    // top overlapping ellipse so we exercise middle-layer drags with layers
    // both below and above.
    let setup_requests = || -> Vec<Request> {
        vec![
            Request::CreateClosedShape {
                create: ClosedShapeCreate {
                    shape: ClosedShapeKind::Rectangle,
                    start: Point { x: 40., y: 40. },
                    end: Point { x: 160., y: 120. },
                    style: ElementStyle {
                        color: "#ef4444".into(),
                        fill: Some("#ef444440".into()),
                        stroke_width: 6.,
                        stroke_enabled: Some(true),
                        drop_shadow: Some(true),
                        ..Default::default()
                    },
                    opacity: 100.,
                },
            },
            Request::CreateOpenShape {
                create: OpenShapeCreate {
                    shape: OpenShapeKind::Arrow,
                    start: Point { x: 120., y: 240. },
                    end: Point { x: 300., y: 100. },
                    style: ElementStyle {
                        color: "#22c55e".into(),
                        fill: None,
                        stroke_width: 14.,
                        stroke_enabled: Some(true),
                        drop_shadow: Some(true),
                        ..Default::default()
                    },
                    opacity: 100.,
                },
            },
            Request::CreateText {
                create: TextCreate {
                    point: Point { x: 90., y: 140. },
                    text: "Moving down".into(),
                    font_size: 24.,
                    font_family: "rounded".into(),
                    color: "#ffffff".into(),
                    style_preset: Some("rounded-box".into()),
                    drop_shadow: Some(true),
                    drop_shadow_style: None,
                },
            },
            Request::CreateClosedShape {
                create: ClosedShapeCreate {
                    shape: ClosedShapeKind::Ellipse,
                    start: Point { x: 200., y: 130. },
                    end: Point { x: 310., y: 220. },
                    style: ElementStyle {
                        color: "#38bdf8".into(),
                        fill: Some("#38bdf860".into()),
                        stroke_width: 5.,
                        stroke_enabled: Some(true),
                        drop_shadow: Some(true),
                        ..Default::default()
                    },
                    opacity: 90.,
                },
            },
        ]
    };
    for req in setup_requests() {
        editor.execute(req).unwrap();
    }
    for req in setup_requests() {
        reference.execute(req).unwrap();
    }

    let rect_id = editor.snapshot().document.elements[1].base().id.clone();
    let arrow_id = editor.snapshot().document.elements[2].base().id.clone();
    let text_id = editor.snapshot().document.elements[3].base().id.clone();
    let ref_rect_id = reference.snapshot().document.elements[1].base().id.clone();
    let ref_arrow_id = reference.snapshot().document.elements[2].base().id.clone();
    let ref_text_id = reference.snapshot().document.elements[3].base().id.clone();

    // 1. Multi-step DragMove of the shadowed text layer (underneath the top
    //    ellipse!) across the canvas and past the right edge, then back.
    let moves = [
        (30., 10.),
        (120., 25.),
        (260., 15.),
        (420., 15.),
        (140., -20.),
    ];
    let make_move = |id: &str, dx: f64, dy: f64| Request::Layer {
        id: id.to_owned(),
        edit: LayerEdit::DragMove {
            delta_x: dx,
            delta_y: dy,
            display_scale: 1.,
        },
    };
    let mut last_preview_pixels = None;
    for (step, (dx, dy)) in moves.into_iter().enumerate() {
        let preview = editor
            .preview_drawing_with_geometry(make_move(&text_id, dx, dy))
            .unwrap();
        let damage = preview
            .damage
            .as_ref()
            .expect("incremental DragMove must report PreviewDamage");
        assert!(
            u64::from(damage.rect.2) * u64::from(damage.rect.3) < 480 * 320,
            "step {step} damage {:?} should be smaller than full canvas",
            damage.rect
        );
        // Compare against an independent full commit on `reference` (undoing
        // after checking so `reference` stays at the same base document).
        reference.execute(make_move(&ref_text_id, dx, dy)).unwrap();
        assert_eq!(
            *preview.pixels,
            *reference.pixels(),
            "DragMove step {step} incremental pixels must match full render"
        );
        reference.execute(Request::Undo).unwrap();
        last_preview_pixels = Some(preview.pixels);
    }

    // Committing the final DragMove reuses the last preview pixels with zero
    // re-render (Arc::ptr_eq).
    editor.execute(make_move(&text_id, 140., -20.)).unwrap();
    reference
        .execute(make_move(&ref_text_id, 140., -20.))
        .unwrap();
    assert!(
        Arc::ptr_eq(&editor.pixels(), last_preview_pixels.as_ref().unwrap()),
        "committing an identical DragMove should adopt cached preview pixels"
    );
    assert_eq!(*editor.pixels(), *reference.pixels());

    // 2. Rotate + Resize previews on the shadowed rectangle.
    let rect_edits = [
        LayerEdit::Rotate { radians: 0.45 },
        LayerEdit::Rotate { radians: 1.1 },
        LayerEdit::Resize {
            handle: ResizeHandle::Se,
            current: Point { x: 220., y: 170. },
            display_scale: 1.,
            lock_aspect: false,
        },
    ];
    for edit in rect_edits {
        let preview = editor
            .preview_drawing_with_geometry(Request::Layer {
                id: rect_id.clone(),
                edit: edit.clone(),
            })
            .unwrap();
        assert!(preview.damage.is_some());
        reference
            .execute(Request::Layer {
                id: ref_rect_id.clone(),
                edit,
            })
            .unwrap();
        assert_eq!(*preview.pixels, *reference.pixels());
        reference.execute(Request::Undo).unwrap();
    }

    // 3. Curve handle drag on the shadowed arrow.
    for point in [Point { x: 220., y: 60. }, Point { x: 260., y: 190. }] {
        let edit = LayerEdit::Curve {
            edit: CurveEdit::Move {
                handle: CurveHandle::Start,
                point,
            },
        };
        let preview = editor
            .preview_drawing_with_geometry(Request::Layer {
                id: arrow_id.clone(),
                edit: edit.clone(),
            })
            .unwrap();
        assert!(preview.damage.is_some());
        reference
            .execute(Request::Layer {
                id: ref_arrow_id.clone(),
                edit,
            })
            .unwrap();
        assert_eq!(*preview.pixels, *reference.pixels());
        reference.execute(Request::Undo).unwrap();
    }

    // 4. Drawing a brand-new shape and freehand path on top of existing layers.
    let star = ClosedShapeCreate {
        shape: ClosedShapeKind::Star,
        start: Point { x: 20., y: 200. },
        end: Point { x: 110., y: 290. },
        style: ElementStyle {
            color: "#f59e0b".into(),
            fill: Some("#f59e0b80".into()),
            stroke_width: 4.,
            stroke_enabled: Some(true),
            drop_shadow: Some(true),
            ..Default::default()
        },
        opacity: 100.,
    };
    let preview = editor
        .preview_drawing_with_geometry(Request::CreateClosedShape {
            create: star.clone(),
        })
        .unwrap();
    assert!(preview.damage.is_some());
    reference
        .execute(Request::CreateClosedShape { create: star })
        .unwrap();
    assert_eq!(*preview.pixels, *reference.pixels());
    reference.execute(Request::Undo).unwrap();

    let freehand = FreehandPathCreate {
        points: vec![
            Point { x: 320., y: 40. },
            Point { x: 360., y: 90. },
            Point { x: 410., y: 70. },
        ],
        style: ElementStyle {
            color: "#a855f7".into(),
            fill: None,
            stroke_width: 8.,
            stroke_enabled: Some(true),
            drop_shadow: Some(true),
            ..Default::default()
        },
        opacity: 100.,
    };
    let preview = editor
        .preview_drawing_with_geometry(Request::CreateFreehandPath {
            create: freehand.clone(),
        })
        .unwrap();
    assert!(preview.damage.is_some());
    reference
        .execute(Request::CreateFreehandPath { create: freehand })
        .unwrap();
    assert_eq!(*preview.pixels, *reference.pixels());
    reference.execute(Request::Undo).unwrap();
}

/// Hosts keep showing the last preview frame while the next one renders, so
/// each frame is painted into the one before it. That frame still shows the
/// dragged layer where it was two moves ago, including under a layer above,
/// and every frame must still equal a whole render.
#[test]
fn gesture_previews_painted_into_an_older_frame_match_full_renders() {
    use captures_app::editor::{ClosedShapeCreate, ClosedShapeKind, ElementStyle};

    let data = tempfile::tempdir().unwrap();
    let image = RgbaImage::from_fn(480, 320, |x, y| {
        Rgba([
            (x % 256) as u8,
            ((y * 3) % 256) as u8,
            ((x ^ y) % 256) as u8,
            255,
        ])
    });
    let capture =
        captures_app::persist_screenshot(&data.path().join("history"), &image, CaptureMode::Region)
            .unwrap();
    let open = || {
        EditorSession::open(OpenRequest {
            drafts_root: data.path().join("editor-drafts"),
            history_root: data.path().join("history"),
            artifact_id: capture.entry.id.clone(),
            source_artifact_id: None,
        })
        .unwrap()
    };
    let shape =
        |shape, start: (f64, f64), end: (f64, f64), color: &str| Request::CreateClosedShape {
            create: ClosedShapeCreate {
                shape,
                start: Point {
                    x: start.0,
                    y: start.1,
                },
                end: Point { x: end.0, y: end.1 },
                style: ElementStyle {
                    color: color.into(),
                    fill: Some(format!("{color}80")),
                    stroke_width: 4.,
                    stroke_enabled: Some(true),
                    ..Default::default()
                },
                opacity: 100.,
            },
        };
    let mut editor = open();
    let mut reference = open();
    for session in [&mut editor, &mut reference] {
        // The dragged rectangle, then an ellipse above it near the bottom left.
        session
            .execute(shape(
                ClosedShapeKind::Rectangle,
                (20., 20.),
                (80., 60.),
                "#ef4444",
            ))
            .unwrap();
        session
            .execute(shape(
                ClosedShapeKind::Ellipse,
                (20., 200.),
                (60., 240.),
                "#38bdf8",
            ))
            .unwrap();
    }
    let id = editor.snapshot().document.elements[1].base().id.clone();
    let reference_id = reference.snapshot().document.elements[1].base().id.clone();
    let drag = |id: &str, (delta_x, delta_y): (f64, f64)| Request::Layer {
        id: id.to_owned(),
        edit: LayerEdit::DragMove {
            delta_x,
            delta_y,
            display_scale: 1.,
        },
    };
    // Over the ellipse, right of it, up and away (the ellipse is then only
    // under the frame from two moves back), then further right twice.
    let moves = [
        (0., 170.),
        (200., 170.),
        (200., 20.),
        (300., 20.),
        (300., 60.),
        (360., 100.),
    ];
    let mut shown = None;
    for (step, delta) in moves.into_iter().enumerate() {
        let preview = editor
            .preview_drawing_with_geometry(drag(&id, delta))
            .unwrap();
        assert!(preview.damage.is_some(), "step {step} is incremental");
        reference.execute(drag(&reference_id, delta)).unwrap();
        assert!(
            *preview.pixels == *reference.pixels(),
            "step {step} matches a whole render"
        );
        reference.execute(Request::Undo).unwrap();
        // Like a host, show this frame until the next one replaces it.
        shown = Some(preview.pixels);
    }
    editor.execute(drag(&id, (360., 100.))).unwrap();
    assert!(Arc::ptr_eq(&editor.pixels(), shown.as_ref().unwrap()));
}
