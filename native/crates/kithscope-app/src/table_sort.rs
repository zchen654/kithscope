//! NSH reports title presses and indicator presses separately. Both must
//! advance the controlled table order once, using the same column key.
use nsh_base::{DataTableColumn, DataTableColumnPress, DataTableSort, DataTableSortDirection};

/// NSH mounts the sort button once. Keep collapsed columns sortable in
/// their definition so a later metrics answer can reveal the button.
pub(crate) fn headings(mut columns: Vec<DataTableColumn>, active: &str) -> Vec<DataTableColumn> {
    for col in columns.iter_mut().filter(|c| visible(c)) {
        let name = matches!(col.key.as_str(), "name" | "/metadata/name");
        col.header_class = Some(
            match (name, col.key == active) {
                (true, true) => "pl-[20px] pr-[6px] hover:bg-hover text-foreground font-medium",
                (true, false) => "pl-[20px] pr-[6px] hover:bg-hover",
                (false, true) => "pr-[6px] hover:bg-hover text-foreground font-medium",
                (false, false) => "pr-[6px] hover:bg-hover",
            }
            .into(),
        );
    }
    columns
}

fn visible(c: &DataTableColumn) -> bool {
    c.sortable && c.width.is_none_or(|width| width.0 > 0.)
}

pub(crate) fn header(columns: &[DataTableColumn], press: &DataTableColumnPress) -> Option<String> {
    columns
        .get(press.column as usize)
        .filter(|c| visible(c))
        .map(|c| c.key.to_string())
}

/// A sort indicator returns None on its last step. It still belongs to the
/// active column, even when the app uses a different first direction.
pub(crate) fn advance(
    current: Option<&DataTableSort>,
    column: Option<&str>,
) -> Option<DataTableSort> {
    use DataTableSortDirection::{Ascending, Descending};
    let key = column.or_else(|| current.map(|s| s.key.as_str()))?;
    let largest_first = matches!(key, "cpu" | "memory" | "restarts");
    let first = if largest_first { Descending } else { Ascending };
    let mut sort = DataTableSort::default();
    sort.key = key.to_owned().into();
    sort.direction = match current.filter(|s| s.key == key) {
        None => first,
        Some(current) if current.direction == first => {
            if largest_first {
                Ascending
            } else {
                Descending
            }
        }
        Some(_) => return None,
    };
    Some(sort)
}

#[test]
fn titles_and_indicators_cycle_from_the_most_useful_direction() {
    use DataTableSortDirection::{Ascending, Descending};
    let memory = advance(None, Some("memory")).unwrap();
    assert_eq!(memory.direction, Descending);
    let least = advance(Some(&memory), None).unwrap();
    assert_eq!(least.direction, Ascending);
    assert!(advance(Some(&least), Some("memory")).is_none());
    assert_eq!(
        advance(Some(&least), Some("cpu")).unwrap().direction,
        Descending
    );
    let name = advance(Some(&memory), Some("name")).unwrap();
    assert_eq!(name.direction, Ascending);
    let last = advance(Some(&name), Some("name")).unwrap();
    assert_eq!(last.direction, Descending);
    assert!(advance(Some(&last), None).is_none());
}
