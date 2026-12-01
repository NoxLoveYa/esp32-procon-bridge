import { createContext, useContext } from "react";

/**
 * The id of the help line of the setting a control sits in (`settings/Row.tsx` provides it). A control puts it on its focusable element
 * as `aria-describedby`, so a screen reader reads the help with the control and not only next to it. Outside a row it is undefined.
 */
export const DescribedBy = createContext<string | undefined>(undefined);

export const useDescribedBy = (): string | undefined => useContext(DescribedBy);
