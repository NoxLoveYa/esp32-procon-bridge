/** What a group of the settings drawer is given: which of its rows the search and "Show advanced" let through. */
export interface GroupProps {
  show: (id: string) => boolean;
}
