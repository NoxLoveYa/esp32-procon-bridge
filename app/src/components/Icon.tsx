const PATHS = {
  chevron: "M3.5 6l4.5 4.5L12.5 6",
  check: "M3 8.5l3.2 3.2L13 4.5",
  close: "M4 4l8 8M12 4L4 12",
  live: "M1.5 8h2.2l1.6-4 3 8 1.6-4h4.6",
  latency: "M1.5 8h3l1.8-5 3.4 10 1.8-5h3",
  settings: "M2 4.5h3.5M9 4.5h5M2 8h6M11.5 8H14M2 11.5h2M7.5 11.5H14M7 3v3M10 6.5v3M5 10v3",
  firmware: "M4.5 4.5h7v7h-7zM6.5 2v2.5M9.5 2v2.5M6.5 11.5V14M9.5 11.5V14M2 6.5h2.5M2 9.5h2.5M11.5 6.5H14M11.5 9.5H14",
  log: "M3 4h10M3 8h10M3 12h6",
  gamepad: "M5 5h6a3.2 3.2 0 013.1 2.6l.6 3a1.9 1.9 0 01-3.2 1.7L10.2 11H5.8l-1.3 1.3a1.9 1.9 0 01-3.2-1.7l.6-3A3.2 3.2 0 015 5zM5.2 7v2.4M4 8.2h2.4M10.6 7.4v.01M12 8.8v.01",
  console: "M5.5 2.5h5a1 1 0 011 1v9a1 1 0 01-1 1h-5a1 1 0 01-1-1v-9a1 1 0 011-1zM7 5.5v.01M9 10.5v.01",
  link: "M6.7 9.3l2.6-2.6M5.3 8L3.9 9.4a2.2 2.2 0 003.1 3.1L8.4 11M10.7 8l1.4-1.4a2.2 2.2 0 00-3.1-3.1L7.6 5",
  warn: "M8 2.5l6 10.5H2zM8 6.8v3M8 11.6v.01",
  search: "M7 2.5a4.5 4.5 0 100 9 4.5 4.5 0 000-9zM10.3 10.3l3.2 3.2",
  touch: "M2.5 4.5h11a1 1 0 011 1v5a1 1 0 01-1 1h-11a1 1 0 01-1-1v-5a1 1 0 011-1zM8 8v.01",
  plug: "M6 2v3M10 2v3M4.5 5h7v2.5a3.5 3.5 0 01-7 0zM8 11v3",
  app: "M2.5 3.5h11a1 1 0 011 1v7a1 1 0 01-1 1h-11a1 1 0 01-1-1v-7a1 1 0 011-1zM1.5 6.5h13",
  reset: "M3 8a5 5 0 109-3M12 2v3H9",
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 14 }: { name: IconName; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.5} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d={PATHS[name]} />
    </svg>
  );
}
