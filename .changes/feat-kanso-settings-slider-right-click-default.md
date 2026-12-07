feat(kanso-settings): reset sliders to default value on right-click of the handle

- Handle right-click (`button == 3`) directly on an `EditableSlider`'s circular handle (`point_hits_slider_handle`) to jump immediately to its configured default value, update the inline numeric readout, and fire any live `connect_changed` or `connect_committed` callback once without triggering GTK3's default right-click trough step.
- Add unit and GTK3 tests covering circular handle hit-testing and idempotent reset-to-default commit behavior.
