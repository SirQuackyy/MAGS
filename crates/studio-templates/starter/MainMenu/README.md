# Main menu

Put `MainMenu` in your title scene with `SettingsMenu` and `SaveSlotsScreen`
(`system_kit_hookup kit=main-menu` adds all three) and set **First scene** (New game).

Buttons: Continue (the newest save, shown only when one exists), New game, Load game,
Settings, Credits, Quit. `MainMenu.NewGameRequested` fires before the first scene loads.

Credits, in order: the **Credits scene** field, your `onCredits` handler, or a text asset at
`Resources/Credits` shown in a scrolling panel (the studio's licence & credits audit can write
it).

String keys (`UI` table): `menu.continue`, `menu.new_game`, `menu.load`, `menu.settings`,
`menu.credits`, `menu.quit`, `menu.no_credits`.
