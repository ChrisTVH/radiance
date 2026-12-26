use super::*;
use crate::ui::interaction::{Role, Semantic, control, describe};
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct CompactChoice<T, L>(pub(super) T, pub(super) L);

impl<T, L: AsRef<str>> std::fmt::Display for CompactChoice<T, L> {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str(self.1.as_ref())
    }
}

pub(super) fn category_choices(catalog: &Catalog) -> Vec<CompactChoice<Option<Category>, String>> {
    std::iter::once(None)
        .chain(Category::ALL.into_iter().map(Some))
        .enumerate()
        .map(|(i, category)| CompactChoice(category, catalog.categories[i].to_string()))
        .collect()
}

pub(super) fn compact_filters(
    app: &App,
    catalog: &Catalog,
    colors: Colors,
) -> Element<'static, Message> {
    let statuses = StatusFilter::ALL
        .into_iter()
        .zip(catalog.ui_views_compact_statuses.clone())
        .map(|(filter, label)| CompactChoice(filter, label))
        .collect::<Vec<_>>();
    let categories = category_choices(catalog);
    let status = statuses
        .iter()
        .find(|choice| choice.0 == app.filter)
        .cloned();
    let category = categories
        .iter()
        .find(|choice| choice.0 == app.category)
        .cloned();
    let status_value = status.as_ref().map(ToString::to_string);
    let category_value = category.as_ref().map(ToString::to_string);
    let [order, direction] = history_sort_controls(app, colors);
    row![
        describe(
            pick_list(statuses, status, |choice| Message::Filter(choice.0))
                .id("history.filter.status")
                .style(move |_, status| panel_pick_list(colors, status))
                .menu_style(move |_| panel_pick_menu(colors))
                .handle(picker_icons::handle())
                .padding([3, 4])
                .text_size(13)
                .text_line_height(Pixels(16.0))
                .width(Length::FillPortion(2)),
            Semantic::new(
                "history.filter.status",
                Role::ComboBox,
                catalog.all_statuses.as_ref()
            )
            .public_value(status_value)
        ),
        describe(
            pick_list(categories, category, |choice| Message::Category(choice.0))
                .id("history.filter.category")
                .style(move |_, status| panel_pick_list(colors, status))
                .menu_style(move |_| panel_pick_menu(colors))
                .handle(picker_icons::handle())
                .padding([3, 4])
                .text_size(13)
                .text_line_height(Pixels(16.0))
                .width(Length::FillPortion(3)),
            Semantic::new(
                "history.filter.category",
                Role::ComboBox,
                catalog.file_types.as_ref()
            )
            .public_value(category_value)
        ),
        order,
        direction,
    ]
    .spacing(3)
    .align_y(Alignment::Center)
    .into()
}

pub(super) fn history_sort_controls(app: &App, colors: Colors) -> [Element<'static, Message>; 2] {
    let catalog = app.language.catalog();
    let orders = [
        SortColumn::Name,
        SortColumn::Type,
        SortColumn::Size,
        SortColumn::Status,
        SortColumn::LastAttempt,
        SortColumn::Description,
    ]
    .into_iter()
    .zip(catalog.ui_views_sort_columns.clone())
    .map(|(order, label)| CompactChoice(order, label))
    .collect::<Vec<_>>();
    let order = orders.iter().find(|choice| choice.0 == app.sort).cloned();
    let order_value = order.as_ref().map(ToString::to_string);
    [
        describe(
            pick_list(orders, order, |choice| Message::Sort(choice.0))
                .id("history.sort.column")
                .style(move |_, status| panel_pick_list(colors, status))
                .menu_style(move |_| panel_pick_menu(colors))
                .handle(picker_icons::handle())
                .padding([3, 4])
                .text_size(13)
                .text_line_height(Pixels(16.0))
                .width(Length::FillPortion(2)),
            Semantic::new(
                "history.sort.column",
                Role::ComboBox,
                catalog.ui_views_sort_by.as_ref(),
            )
            .public_value(order_value),
        ),
        control(
            action(if app.descending { "↓" } else { "↑" }, colors, false).padding([1, 4]),
            (!app.has_modal()).then_some(Message::Sort(app.sort)),
            Semantic::new(
                "history.sort.direction",
                Role::Button,
                if app.descending {
                    catalog.ui_views_sort_ascending.as_ref()
                } else {
                    catalog.ui_views_sort_descending.as_ref()
                },
            ),
            colors,
        ),
    ]
}
