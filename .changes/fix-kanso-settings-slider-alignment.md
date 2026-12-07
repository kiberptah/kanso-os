fix(kanso-settings): align sliders and render non-editable unit suffixes inside value fields

- Replace separate outside unit labels with a fixed-width `NumericValueField` container that auto-renders non-editable, non-focusable unit suffixes (`%`, `x`, `px`, `ms`, `/s`, `°`) inside the value field frame on the right.
- Enforce uniform slider track (`SLIDER_TRACK_WIDTH`) and value field (`SLIDER_VALUE_FIELD_WIDTH`) widths across all `EditableSlider` rows and color picker channel inputs so every slider and numeric field aligns cleanly down every card and page.
- Add GTK3 allocation tests verifying exact horizontal alignment across unitless and unit-bearing rows and inline non-editable unit behavior.
