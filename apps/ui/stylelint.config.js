// CSS lint (DESIGN.md §4 and §15). Runs in `dev/truckbed check`.
// Colors, font sizes and z-index come from tokens, and layout uses logical properties.

/** @type {import('stylelint').Config} */
export default {
  rules: {
    "color-no-hex": [true, { message: "Use a color token from tokens.css (DESIGN.md §4.1)" }],
    "color-named": ["never", { message: "Use a color token from tokens.css (DESIGN.md §4.1)" }],
    // `color-mix` is allowed: it mixes tokens.
    "function-disallowed-list": [
      ["rgb", "rgba", "hsl", "hsla", "oklch", "oklab", "lch", "lab"],
      { message: "Use a token from tokens.css (DESIGN.md §4.1)" },
    ],
    "declaration-property-value-disallowed-list": [
      {
        "font-size": ["/px$/"],
        "z-index": ["/^-?\\d+$/"],
      },
      { message: "Use a type/z-index token (DESIGN.md §4.3, §4.8)" },
    ],
    // Logical properties so RTL works (DESIGN.md §15).
    "property-disallowed-list": [
      [
        "margin-left", "margin-right", "padding-left", "padding-right",
        "border-left", "border-right", "text-align-last",
        "width", "height", "min-width", "max-width", "min-height", "max-height",
        "margin-top", "margin-bottom", "padding-top", "padding-bottom",
      ],
      { message: "Use the logical property (DESIGN.md §15)" },
    ],
  },
  overrides: [
    {
      // The token and theme files are where raw values live.
      files: ["src/styles/tokens.css", "src/styles/themes.css"],
      rules: {
        "color-no-hex": null,
        "function-disallowed-list": null,
        "declaration-property-value-disallowed-list": null,
      },
    },
  ],
};