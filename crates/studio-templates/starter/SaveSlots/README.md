# Save slots screen

Add `SaveSlotsScreen` to the scene (`system_kit_hookup kit=save-slots-ui`), then connect your game:

```csharp
SaveSlotsScreen.CaptureState = () => {
    var data = new SaveData { scene = SceneManager.GetActiveScene().name, playTimeSeconds = playTime };
    inventory.WriteTo(data);           // inventory kit, optional
    return data;
};
SaveSlotsScreen.SlotLoaded += (data, slot) => { inventory.ReadFrom(data); /* … */ };
```

`OpenForSave()` / `OpenForLoad()` show the screen; `SaveTo(slot)`, `LoadSlot(slot)`,
`NewestSlot()` work without UI. Saves go through the core `SaveService` (versioned SaveData,
migration chain, `.bak` recovery), so old saves load after you change SaveData. Thumbnails
(`<slot>.png` next to the save) come from `CaptureThumbnail(this)` — call it just before your
menu appears (the pause-menu kit does). Slot cards read only the file header, so listing never
moves a damaged file; loading does the recovery.

String keys (`UI` table): `saves.title_save`, `saves.title_load`, `saves.autosave`, `saves.slot`,
`saves.empty`, `saves.damaged`, `saves.delete`, `saves.confirm_delete`, `saves.confirm_overwrite`.
