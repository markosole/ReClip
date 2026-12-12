use super::*;
use crate::style_inspector::{ColorRole, Target};

fn editable_leaf(nodes: &[Node], id: NodeId) -> Option<&Node> {
    for node in nodes
        .iter()
        .filter(|n| n.meta().visible && !n.meta().locked)
    {
        if node.id() == id {
            return Some(node);
        }
        if let NodeKind::Group(g) = node.kind()
            && let Some(child) = editable_leaf(g.children(), id)
        {
            return Some(child);
        }
    }
    None
}

impl Options {
    pub(super) fn text_style(&self) -> runeshot_editor::TextStyle {
        runeshot_editor::TextStyle {
            font_family: self.font_family.clone(),
            font_size: self.font_size,
            color: self.color,
            bold: self.bold,
            italic: self.italic,
            align: self.align,
            line_height: self.line_height,
        }
    }

    fn from_node(node: &Node) -> Option<(EditorTool, Self)> {
        let tool = match node.kind() {
            NodeKind::Line(_) => EditorTool::Line,
            NodeKind::Arrow(_) => EditorTool::Arrow,
            NodeKind::Rectangle(s) => {
                if s.style.corner_radius > 0. {
                    EditorTool::RoundedRectangle
                } else {
                    EditorTool::Rectangle
                }
            }
            NodeKind::Ellipse(_) => EditorTool::Ellipse,
            NodeKind::Text(_) => EditorTool::Text,
            NodeKind::StepBadge(_) => EditorTool::Step,
            NodeKind::Blur(_) => EditorTool::Blur,
            NodeKind::Pixelate(_) => EditorTool::Pixelate,
            NodeKind::SecureRedaction(_) => EditorTool::Redact,
            _ => return None,
        };
        let mut o = Self::for_tool(tool);
        o.opacity = node.meta().opacity.get();
        let stroke = match node.kind() {
            NodeKind::Line(l) => Some(&l.style),
            NodeKind::Arrow(a) => {
                o.start_head = a.start_head;
                o.end_head = a.end_head;
                o.head_size = a.head_size;
                Some(&a.line.style)
            }
            NodeKind::Rectangle(s) | NodeKind::Ellipse(s) => {
                o.fill = s.style.fill;
                o.radius = s.style.corner_radius;
                o.corner_radius_placement = s.style.corner_radius_placement;
                s.style.stroke.as_ref()
            }
            NodeKind::StepBadge(s) => {
                o.color = s.fill;
                o.radius = s.radius;
                o.text_color = s.text_color;
                o.badge_number = s.number;
                None
            }
            NodeKind::Text(t) => {
                o.color = t.style.color;
                o.font_size = t.style.font_size;
                o.bold = t.style.bold;
                o.italic = t.style.italic;
                o.align = t.style.align;
                o.font_family.clone_from(&t.style.font_family);
                o.line_height = t.style.line_height;
                None
            }
            NodeKind::Blur(b) => {
                o.radius = b.radius;
                None
            }
            NodeKind::Pixelate(p) => {
                o.radius = p.block_size;
                None
            }
            NodeKind::SecureRedaction(r) => {
                o.color = r.fill;
                None
            }
            _ => None,
        };
        if let Some(stroke) = stroke {
            o.color = stroke.color;
            o.width = stroke.width;
            o.cap = stroke.cap;
            o.pattern = stroke.pattern;
        }
        Some((tool, o))
    }
    fn apply_to(&self, before: &Node) -> Node {
        let mut after = before.clone();
        let kind = after.kind_mut();
        match kind {
            NodeKind::Line(l) => {
                if self.start_head != ArrowHead::None || self.end_head != ArrowHead::None {
                    let mut line = l.clone();
                    line.style = self.stroke();
                    *kind = NodeKind::Arrow(ArrowNode {
                        line,
                        start_head: self.start_head,
                        end_head: self.end_head,
                        head_size: self.head_size,
                    });
                } else {
                    l.style = self.stroke();
                }
            }
            NodeKind::Arrow(a) => {
                a.line.style = self.stroke();
                a.start_head = self.start_head;
                a.end_head = self.end_head;
                a.head_size = self.head_size;
            }
            NodeKind::Rectangle(s) | NodeKind::Ellipse(s) => {
                let original = Self::from_node(before).expect("shape").1;
                if s.style.stroke.is_some()
                    || original.color != self.color
                    || original.width != self.width
                    || self.fill.is_none()
                {
                    s.style.stroke = Some(self.stroke());
                }
                s.style.fill = self.fill;
                s.style.corner_radius = self.radius;
                s.style.corner_radius_placement = self.corner_radius_placement;
            }
            NodeKind::Text(t) => {
                let style = self.text_style();
                if style != t.style {
                    if t.auto_width
                        && let Ok((w, h)) = runeshot_export::measure_text(&t.text, &style, None)
                    {
                        t.bounds = DocumentRect::from_xywh(t.bounds.left(), t.bounds.top(), w, h)
                            .unwrap_or(t.bounds);
                    }
                    t.style = style;
                    t.layout = TextLayout::Fitted;
                }
            }
            NodeKind::StepBadge(s) => {
                s.fill = self.color;
                s.radius = self.radius;
                s.text_color = self.text_color;
                s.number = self.badge_number;
            }
            NodeKind::Blur(b) => b.radius = self.radius,
            NodeKind::Pixelate(p) => p.block_size = self.radius,
            NodeKind::SecureRedaction(r) => r.fill = self.color,
            _ => {}
        }
        after.meta_mut().opacity = Opacity::new(self.opacity).expect("valid inspector opacity");
        after
    }
}
impl State {
    pub(super) fn renumber_badges(&mut self) {
        self.prepare_annotations();
        fn collect(
            nodes: &[Node],
            locked: bool,
            number: &mut u32,
            edits: &mut Vec<EditCommand>,
        ) -> bool {
            for node in nodes {
                let locked = locked || node.meta().locked;
                match node.kind() {
                    NodeKind::StepBadge(s) => {
                        if s.number != *number {
                            if locked {
                                return false;
                            }
                            let mut after = node.clone();
                            let NodeKind::StepBadge(badge) = after.kind_mut() else {
                                unreachable!()
                            };
                            badge.number = *number;
                            edits.push(EditCommand::Replace {
                                id: node.id(),
                                before: node.clone(),
                                after,
                            });
                        }
                        *number = number.saturating_add(1);
                    }
                    NodeKind::Group(g) => {
                        if !collect(g.children(), locked, number, edits) {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
            true
        }
        let Some(runtime) = self.document_runtime() else {
            return;
        };
        let mut next = 1;
        let mut edits = Vec::new();
        if !collect(
            runtime.editor().document().nodes(),
            false,
            &mut next,
            &mut edits,
        ) {
            self.set_status("Unlock badges before renumbering");
            return;
        }
        let before = self.next_badge_number();
        if edits.is_empty() {
            self.annotations.number_sequence.set_automatic_next(next);
        } else if self.commit_annotation(EditCommand::Batch { commands: edits }, "Steps renumbered")
        {
            self.record_badge_sequence(before, next);
        }
    }
    pub(super) fn edit_selected_text(&mut self, tx: &mut Tx) {
        if let Some(id) = self.selected_annotation().map(Node::id)
            && self.begin_text_edit(id)
        {
            tx.focus("annotation-text-input", true);
            tx.instant();
        }
    }

    pub(super) fn begin_text_edit(&mut self, id: NodeId) -> bool {
        self.prepare_annotations();
        if self.text_is_editing() {
            return false;
        }
        let Some(runtime) = self.document_runtime() else {
            return false;
        };
        let Some(node) = editable_leaf(runtime.editor().document().nodes(), id) else {
            return false;
        };
        let NodeKind::Text(t) = node.kind() else {
            return false;
        };
        let Some((_, options)) = Options::from_node(node) else {
            return false;
        };
        let (r, value, auto) = (t.bounds, t.text.clone(), t.auto_width);
        let mut underlay = TransformPreview::new(runtime);
        // Hide the saved glyphs in the preview so the inline editor can take their place.
        let mut hidden = node.clone();
        hidden.meta_mut().visible = false;
        let command = EditCommand::Replace {
            id,
            before: node.clone(),
            after: hidden,
        };
        self.request_transform_preview(&mut underlay, &command);
        self.annotations.editing_node = Some(id);
        self.annotations.text_bounds = Some(r);
        self.annotations.text_auto = auto;
        self.annotations.text_options = Some(options);
        self.annotations.text_edit = rune::TextEdit::new(&value);
        self.annotations.text_underlay = Some(underlay);
        true
    }
    fn selected_annotation(&self) -> Option<&Node> {
        if self.active_editor_tool() != EditorTool::Select {
            return None;
        }
        let r = self.document_runtime()?;
        if r.view().selected_nodes().len() != 1 {
            return None;
        }
        let id = *r.view().selected_nodes().first()?;
        editable_leaf(r.editor().document().nodes(), id)
    }
    pub(super) fn annotation_options(&self) -> Option<(EditorTool, Options)> {
        let active = self.active_editor_tool();
        if active == EditorTool::Select {
            Options::from_node(self.selected_annotation()?)
        } else if supports(active) {
            Some((active, self.drawing_annotation_options(active)))
        } else {
            None
        }
    }

    pub(crate) fn annotation_style_target(&self) -> Option<(DocumentId, Target)> {
        let doc = self.document_runtime()?.id();
        let active = self.active_editor_tool();
        if active == EditorTool::Select {
            let node = self.selected_annotation()?;
            let (tool, _) = Options::from_node(node)?;
            Some((doc, Target::Annotation(tool, Some(node.id()))))
        } else {
            supports(active).then_some((doc, Target::Annotation(active, None)))
        }
    }

    pub(crate) fn annotation_palette_target(&self) -> Option<(DocumentId, Target, ColorRole)> {
        let (document, style) = self.annotation_style_target()?;
        let (tool, options) = self.annotation_options()?;
        has_palette(tool).then(|| {
            let role = options
                .palette_alternate(tool)
                .map_or(ColorRole::Primary, |(role, _)| role);
            (document, style, role)
        })
    }

    pub(crate) fn selected_annotation_width_edit(
        &self,
        tool: EditorTool,
        width: f64,
    ) -> Option<EditCommand> {
        self.selected_annotation_style_edit(tool, |options| options.set_stroke_width(width))
    }

    fn selected_annotation_style_edit(
        &self,
        tool: EditorTool,
        change: impl FnOnce(&mut Options),
    ) -> Option<EditCommand> {
        let before = self.selected_annotation()?;
        let (actual, mut options) = Options::from_node(before)?;
        if actual != tool {
            return None;
        }
        change(&mut options);
        let after = options.apply_to(before);
        (&after != before).then(|| EditCommand::Replace {
            id: before.id(),
            before: before.clone(),
            after,
        })
    }

    pub(crate) fn change_annotation_color(
        &mut self,
        tool: EditorTool,
        role: ColorRole,
        color: Rgba,
    ) {
        self.change_annotation_options(tool, |options| match role {
            ColorRole::Primary => options.color = color,
            ColorRole::Fill => {
                if let Some(fill) = options.fill {
                    options.fill =
                        Rgba::new(color.red(), color.green(), color.blue(), fill.alpha()).ok();
                }
            }
            ColorRole::Number => options.text_color = color,
        });
    }

    pub(super) fn change_annotation_options(
        &mut self,
        tool: EditorTool,
        change: impl FnOnce(&mut Options),
    ) {
        self.prepare_annotations();
        if self.active_editor_tool() == EditorTool::Select {
            if let Some(command) = self.selected_annotation_style_edit(tool, change) {
                self.commit_annotation(command, "Annotation style changed");
            }
        } else if self.active_editor_tool() == tool {
            let mut options = self.drawing_annotation_options(tool);
            change(&mut options);
            *self.annotations.options_mut(tool) = options;
        }
    }
}
