/**
 * Pure collapse decisions for the linear note page.
 *
 * The visual transition itself is CSS (`.rf-collapse-item` in `index.css`);
 * these predicates decide which cards and chapters get `data-collapsed` so the
 * unit tests can cover every transition without a browser.
 */

/** A checked card collapses in place; "show checked" expands it again without clearing the check. */
export function isCardCollapsed(checked: boolean, showChecked: boolean): boolean {
  return checked && !showChecked
}

/** A chapter collapses only once every card inside it is checked and hidden. */
export function isChapterCollapsed(
  cardCount: number,
  visibleCardCount: number,
  showChecked: boolean,
): boolean {
  return cardCount > 0 && visibleCardCount === 0 && !showChecked
}
