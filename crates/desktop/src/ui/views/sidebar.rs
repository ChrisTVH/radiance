use super::filters::category_choices;
use super::*;
use iced::widget::column;
fn status_glyph(filter: StatusFilter) -> Glyph {
    match filter {
        StatusFilter::All => Glyph::AllDownloads,
        StatusFilter::Unfinished => Glyph::Unfinished,
        StatusFilter::Finished => Glyph::Finished,
    }
}

fn category_glyph(category: Option<Category>) -> Glyph {
    match category {
        None => Glyph::AllTypes,
        Some(Category::Archive) => Glyph::Archive,
        Some(Category::Document) => Glyph::Document,
        Some(Category::Music) => Glyph::Music,
        Some(Category::Program) => Glyph::Program,
        Some(Category::Video) => Glyph::Video,
        Some(Category::Other) => Glyph::Other,
    }
}

pub(super) fn sidebar(
    app: &App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let mut statuses = Column::new()
        .spacing(3)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    for (i, filter) in StatusFilter::ALL.into_iter().enumerate() {
        statuses = statuses.push(icon_control(
            status_glyph(filter),
            catalog.statuses[i].to_owned(),
            (!app.has_modal()).then_some(Message::Filter(filter)),
            app.filter == filter,
            colors,
            IconPlacement::Rail,
        ));
    }

    let mut categories = Column::new()
        .spacing(3)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    for CompactChoice(category, label) in category_choices(app, catalog) {
        categories = categories.push(icon_control(
            category_glyph(category),
            label,
            (!app.has_modal()).then_some(Message::Category(category)),
            app.category == category,
            colors,
            IconPlacement::Rail,
        ));
    }

    let menu = column![statuses, container(line(colors)).width(32), categories]
        .spacing(9)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    container(
        scrollable(menu)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(4)
                    .scroller_width(4)
                    .margin(1),
            ))
            .style(flat_scrollbar(colors)),
    )
    .padding([10, 6])
    .width(62)
    .height(Length::Fill)
    .into()
}
