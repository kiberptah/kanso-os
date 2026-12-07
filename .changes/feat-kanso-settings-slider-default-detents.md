feat(kanso-settings): render default-value tick lines on sliders with subtle magnetic detent

- Render a subtle vertical hairline indicator behind each `EditableSlider` track at its canonical default value (automatically adapting to Dark/Light theme foreground and sensitivity).
- Add gentle pointer-drag/click magnetic detent hysteresis (`SLIDER_DETENT_ENTER_PX` / `SLIDER_DETENT_EXIT_PX`) around each slider's default value while keeping keyboard arrow stepping, direct typed entry, and programmatic syncs unobstructed.
- Wire canonical defaults across Appearance & Acrylic (including live Dark/Light `Tint Opacity` defaults), Input, Taskbar, and Displays (dynamically tracking each display's EDID-recommended scale).
