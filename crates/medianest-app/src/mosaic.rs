//! A layout of cards of different sizes in columns: each card spans some
//! columns and rows and takes the first free spot from the top. The number
//! of columns follows the width, so cards keep a sensible size in a narrow
//! window and a wide one alike.

use iced::advanced::layout::{Limits, Node};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, overlay, renderer};
use iced::mouse::{self, Cursor};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::card::{GAP, pack};

pub struct Mosaic<'a, Message> {
    max_columns: usize,
    min_column_width: f32,
    row_height: f32,
    children: Vec<Element<'a, Message>>,
    spans: Vec<(usize, usize)>,
}

impl<Message> std::fmt::Debug for Mosaic<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mosaic")
            .field("cards", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<'a, Message> Mosaic<'a, Message> {
    /// Up to `max_columns` columns, each at least `min_column_width` wide,
    /// with rows `row_height` tall.
    #[must_use]
    pub fn new(max_columns: usize, min_column_width: f32, row_height: f32) -> Self {
        Self {
            max_columns: max_columns.max(1),
            min_column_width,
            row_height,
            children: Vec::new(),
            spans: Vec::new(),
        }
    }

    /// Adds a card spanning `columns` by `rows`.
    #[must_use]
    pub fn push(
        mut self,
        columns: usize,
        rows: usize,
        child: impl Into<Element<'a, Message>>,
    ) -> Self {
        self.children.push(child.into());
        self.spans.push((columns.max(1), rows.max(1)));
        self
    }

    fn columns(&self, width: f32) -> usize {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let fit = ((width + GAP) / (self.min_column_width + GAP))
            .floor()
            .max(1.0) as usize;
        fit.min(self.max_columns)
    }
}

#[allow(clippy::cast_precision_loss)]
fn span(count: usize, unit: f32) -> f32 {
    count as f32 * unit + count.saturating_sub(1) as f32 * GAP
}

impl<Message> Widget<Message, Theme, Renderer> for Mosaic<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &Limits) -> Node {
        let width = limits.max().width;
        let columns = self.columns(width);
        #[allow(clippy::cast_precision_loss)]
        let column_width = (width - GAP * (columns - 1) as f32) / columns as f32;
        let spots = pack(&self.spans, columns);
        let mut height: f32 = 0.0;
        let nodes = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(spots.iter().zip(&self.spans))
            .map(|((child, state), (&(column, row), &(wide, tall)))| {
                let size = Size::new(
                    span(wide.min(columns), column_width),
                    span(tall, self.row_height),
                );
                #[allow(clippy::cast_precision_loss)]
                let at = Point::new(
                    column as f32 * (column_width + GAP),
                    row as f32 * (self.row_height + GAP),
                );
                height = height.max(at.y + size.height);
                child
                    .as_widget_mut()
                    .layout(state, renderer, &Limits::new(size, size))
                    .move_to(at)
            })
            .collect();
        Node::with_children(Size::new(width, height), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, state), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(state, layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        for ((child, state), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, state), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        for ((child, state), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .filter(|(_, layout)| layout.bounds().intersects(viewport))
        {
            child
                .as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Mosaic<'a, Message>> for Element<'a, Message> {
    fn from(mosaic: Mosaic<'a, Message>) -> Self {
        Element::new(mosaic)
    }
}
