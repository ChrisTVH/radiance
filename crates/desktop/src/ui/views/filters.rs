use super::*;
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct CompactChoice<T, L>(pub(super) T, pub(super) L);

impl<T, L: AsRef<str>> std::fmt::Display for CompactChoice<T, L> {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str(self.1.as_ref())
    }
}

pub(super) fn category_choices(
    app: &App,
    catalog: &Catalog,
) -> Vec<CompactChoice<Option<Category>, String>> {
    std::iter::once(None)
        .chain(Category::ALL.into_iter().map(Some))
        .enumerate()
        .map(|(i, category)| {
            let label = category
                .map(|category| &app.preferences.rule(category).name)
                .filter(|name| !name.is_empty())
                .map_or_else(|| catalog.categories[i].to_owned(), Clone::clone);
            CompactChoice(category, label)
        })
        .collect()
}

pub(super) fn compact_filters(
    app: &App,
    catalog: &'static Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let spanish = app.language == Language::Spanish;
    let statuses = StatusFilter::ALL
        .into_iter()
        .zip(if spanish {
            ["Todas", "Pendientes", "Finalizadas"]
        } else {
            ["All status", "Unfinished", "Finished"]
        })
        .map(|(filter, label)| CompactChoice(filter, label))
        .collect::<Vec<_>>();
    let categories = category_choices(app, catalog);
    let status = statuses
        .iter()
        .copied()
        .find(|choice| choice.0 == app.filter);
    let category = categories
        .iter()
        .find(|choice| choice.0 == app.category)
        .cloned();
    let [order, direction] = history_sort_controls(app, colors);
    row![
        pick_list(statuses, status, |choice| Message::Filter(choice.0))
            .style(move |_, status| panel_pick_list(colors, status))
            .menu_style(move |_| panel_pick_menu(colors))
            .handle(picker_icons::handle())
            .padding([3, 4])
            .text_size(13)
            .text_line_height(Pixels(16.0))
            .width(Length::FillPortion(2)),
        pick_list(categories, category, |choice| Message::Category(choice.0))
            .style(move |_, status| panel_pick_list(colors, status))
            .menu_style(move |_| panel_pick_menu(colors))
            .handle(picker_icons::handle())
            .padding([3, 4])
            .text_size(13)
            .text_line_height(Pixels(16.0))
            .width(Length::FillPortion(3)),
        order,
        direction,
    ]
    .spacing(3)
    .align_y(Alignment::Center)
    .into()
}

pub(super) fn history_sort_controls(app: &App, colors: Colors) -> [Element<'static, Message>; 2] {
    let spanish = app.language == Language::Spanish;
    let orders = [
        SortColumn::Name,
        SortColumn::Type,
        SortColumn::Size,
        SortColumn::Status,
        SortColumn::LastAttempt,
        SortColumn::Description,
    ]
    .into_iter()
    .zip(if spanish {
        ["Nombre", "Tipo", "Tamaño", "Estado", "Fecha", "Notas"]
    } else {
        ["Name", "Type", "Size", "Status", "Date", "Notes"]
    })
    .map(|(order, label)| CompactChoice(order, label))
    .collect::<Vec<_>>();
    let order = orders.iter().copied().find(|choice| choice.0 == app.sort);
    [
        pick_list(orders, order, |choice| Message::Sort(choice.0))
            .style(move |_, status| panel_pick_list(colors, status))
            .menu_style(move |_| panel_pick_menu(colors))
            .handle(picker_icons::handle())
            .padding([3, 4])
            .text_size(13)
            .text_line_height(Pixels(16.0))
            .width(Length::FillPortion(2))
            .into(),
        action(if app.descending { "↓" } else { "↑" }, colors, false)
            .padding([1, 4])
            .on_press_maybe((!app.has_modal()).then_some(Message::Sort(app.sort)))
            .into(),
    ]
}
