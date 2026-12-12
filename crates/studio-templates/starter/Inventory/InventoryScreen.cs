using System;
using System.Collections.Generic;
using Game.Starter.UI;
using UnityEngine;
using UnityEngine.UIElements;
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
using UnityEngine.InputSystem;
#endif

namespace Game.Starter.Items
{
    /// <summary>
    /// Inventory + crafting screen (UI Toolkit, themed by StarterTheme.uss): an icon grid with
    /// stack counts and rarity borders, a tooltip with stats and Use / Equip / Split buttons,
    /// the equipped items, and a Crafting tab listing the database's recipes with what is
    /// missing. Mouse: drag &amp; drop to move / merge / swap. Gamepad / keyboard: move focus
    /// over the slots, press Submit (A / Enter) on one slot and then on another to move it.
    /// Toggle with I / gamepad Y (north) or <see cref="Toggle"/>. Labels are <c>inventory.*</c>
    /// keys in the UI string table.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class InventoryScreen : MonoBehaviour, IUiScreen
    {
        [SerializeField] Inventory inventory = null;
        [SerializeField] Equipment equipment = null;
        [SerializeField] ItemDatabase database = null;
        [Min(1)] [SerializeField] int columns = 6;
        [Tooltip("Crafting station available here (empty = only recipes without a station).")]
        [SerializeField] string station = "";
        [SerializeField] bool pauseWhileOpen = true;
        [SerializeField] int sortingOrder = 260;
#if ENABLE_LEGACY_INPUT_MANAGER
        [SerializeField] KeyCode toggleKey = KeyCode.I;
#endif

        /// <summary>The player used a consumable (apply its effects; it was already removed).</summary>
        public static event Action<ItemDefinition> ItemUsed;

        public static InventoryScreen Instance { get; private set; }

        UIDocument _doc;
        StyleSheet _style;
        VisualElement _root;
        VisualElement _grid;
        VisualElement _side;
        VisualElement _crafting;
        VisualElement _ghost;
        Label _weight;
        bool _built;
        bool _craftTab;
        bool _paused;
        float _savedTimeScale = 1f;
        int _focus = -1;
        int _selected = -1;
        int _dragFrom = -1;
        int _dragPointer = -1;
        readonly List<VisualElement> _slots = new List<VisualElement>();

        public bool IsOpen => ScreenHost.IsVisible(_root);

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            ItemUsed = null;
            Instance = null;
        }

        void Awake()
        {
            Instance = this;
            if (inventory == null) inventory = GetComponent<Inventory>();
            if (equipment == null) equipment = GetComponent<Equipment>();
            _doc = ScreenHost.Create(gameObject, sortingOrder);
            _style = Resources.Load<StyleSheet>("StarterInventory");
        }

        void OnEnable()
        {
            _built = false;
            if (inventory != null) inventory.Changed += Refresh;
            if (equipment != null) equipment.Changed += Refresh;
        }

        void OnDisable()
        {
            if (inventory != null) inventory.Changed -= Refresh;
            if (equipment != null) equipment.Changed -= Refresh;
            if (_paused) Unpause();
        }

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
            UiStack.Remove(this);
        }

        void Update()
        {
            if (!_built) Build();
            if (TogglePressed() && (UiStack.Top == null || UiStack.Top == (IUiScreen)this)) Toggle();
        }

        public void Toggle()
        {
            if (IsOpen) Close();
            else UiStack.Push(this);
        }

        public void Close()
        {
            if (UiStack.Top == (IUiScreen)this) UiStack.Back();
            else
            {
                Hide();
                UiStack.Remove(this);
            }
        }

        public void Show()
        {
            if (!_built) Build();
            if (pauseWhileOpen && !_paused)
            {
                _paused = true;
                _savedTimeScale = Time.timeScale;
                Time.timeScale = 0f;
                StarterInput.Enabled = false;
                UnityEngine.Cursor.lockState = CursorLockMode.None;
                UnityEngine.Cursor.visible = true;
            }
            ScreenHost.SetVisible(_root, true);
            Refresh();
            if (_slots.Count > 0) _slots[0].Focus();
        }

        public void Hide()
        {
            EndDrag();
            _selected = -1;
            ScreenHost.SetVisible(_root, false);
            if (_paused) Unpause();
        }

        void Unpause()
        {
            _paused = false;
            Time.timeScale = _savedTimeScale;
            StarterInput.Enabled = true;
        }

        bool TogglePressed()
        {
#if STARTER_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            if (Keyboard.current != null && Keyboard.current[Key.I].wasPressedThisFrame) return true;
            return Gamepad.current != null && Gamepad.current.buttonNorth.wasPressedThisFrame;
#elif ENABLE_LEGACY_INPUT_MANAGER
            return Input.GetKeyDown(toggleKey) || Input.GetKeyDown(KeyCode.JoystickButton3);
#else
            return false;
#endif
        }

        ItemDatabase Database => database != null ? database : ItemDatabase.Load();

        // ------------------------------------------------------------------ layout

        void Build()
        {
            if (_doc == null || _doc.rootVisualElement == null) return;
            bool open = IsOpen;
            _root = ScreenHost.BuildRoot(_doc, "inventory-root", _style);
            VisualElement panel = ScreenHost.Panel(_root, null);
            panel.AddToClassList("inv-panel");
            var tabs = new VisualElement();
            tabs.AddToClassList("studio-tabs");
            Button items = ScreenHost.AddButton(tabs, UiText.Get("inventory.tab.items", "Items"), () => SetTab(false), "studio-tab");
            Button craft = ScreenHost.AddButton(tabs, UiText.Get("inventory.tab.crafting", "Crafting"), () => SetTab(true), "studio-tab");
            items.name = "inv-tab-items";
            craft.name = "inv-tab-crafting";
            panel.Add(tabs);
            var body = new VisualElement();
            body.AddToClassList("inv-body");
            panel.Add(body);
            _grid = new VisualElement();
            _grid.AddToClassList("inv-grid");
            body.Add(_grid);
            _crafting = new ScrollView();
            _crafting.AddToClassList("inv-crafting");
            body.Add(_crafting);
            _side = new VisualElement();
            _side.AddToClassList("inv-side");
            body.Add(_side);
            var footer = new VisualElement();
            footer.AddToClassList("studio-row");
            footer.AddToClassList("inv-footer");
            _weight = ScreenHost.AddLabel(footer, "", "studio-dim");
            ScreenHost.AddButton(footer, UiText.Get("ui.close", "Close"), Close, "studio-primary");
            panel.Add(footer);
            _ghost = new VisualElement();
            _ghost.AddToClassList("inv-ghost");
            _ghost.pickingMode = PickingMode.Ignore;
            ScreenHost.SetVisible(_ghost, false);
            _root.Add(_ghost);
            _root.RegisterCallback<PointerMoveEvent>(OnPointerMove);
            _root.RegisterCallback<PointerUpEvent>(OnPointerUp);
            ScreenHost.OnCancel(_root, () =>
            {
                if (_selected >= 0)
                {
                    _selected = -1;
                    Refresh();
                }
                else Close();
            });
            _built = true;
            if (open) ScreenHost.SetVisible(_root, true);
            SetTab(_craftTab);
        }

        void SetTab(bool crafting)
        {
            _craftTab = crafting;
            ScreenHost.SetVisible(_grid, !crafting);
            ScreenHost.SetVisible(_crafting, crafting);
            VisualElement t1 = _root.Q("inv-tab-items"), t2 = _root.Q("inv-tab-crafting");
            t1?.EnableInClassList("studio-selected", !crafting);
            t2?.EnableInClassList("studio-selected", crafting);
            Refresh();
        }

        void Refresh()
        {
            if (!_built || inventory == null || !IsOpen) return;
            RebuildGrid();
            RebuildSide();
            if (_craftTab) RebuildCrafting();
            float max = inventory.MaxWeight;
            _weight.text = max > 0f
                ? UiText.Format("inventory.weight", "Weight {0:0.#} / {1:0.#}", inventory.Weight, max)
                : UiText.Format("inventory.weight_free", "Weight {0:0.#}", inventory.Weight);
        }

        void RebuildGrid()
        {
            if (_slots.Count != inventory.SlotCount)
            {
                _grid.Clear();
                _slots.Clear();
                for (int i = 0; i < inventory.SlotCount; i++)
                {
                    int index = i;
                    var slot = new VisualElement { focusable = true, userData = index };
                    slot.AddToClassList("inv-slot");
                    var icon = new VisualElement { name = "icon", pickingMode = PickingMode.Ignore };
                    icon.AddToClassList("inv-icon");
                    slot.Add(icon);
                    var count = new Label { name = "count", pickingMode = PickingMode.Ignore };
                    count.AddToClassList("inv-count");
                    slot.Add(count);
                    slot.RegisterCallback<PointerEnterEvent>(_ => SetFocus(index));
                    slot.RegisterCallback<FocusInEvent>(_ => SetFocus(index));
                    slot.RegisterCallback<PointerDownEvent>(e => BeginDrag(index, e));
                    slot.RegisterCallback<NavigationSubmitEvent>(e =>
                    {
                        SelectOrPlace(index);
                        e.StopPropagation();
                    });
                    _grid.Add(slot);
                    _slots.Add(slot);
                }
                _grid.style.width = columns * 88;
            }
            IReadOnlyList<InventorySlot> slots = inventory.Slots;
            for (int i = 0; i < _slots.Count; i++)
            {
                VisualElement v = _slots[i];
                InventorySlot s = i < slots.Count ? slots[i] : default;
                VisualElement icon = v.Q("icon");
                var count = v.Q<Label>("count");
                foreach (string r in new[] { "common", "uncommon", "rare", "epic", "legendary" }) v.RemoveFromClassList("inv-rarity-" + r);
                v.EnableInClassList("inv-selected", i == _selected);
                if (s.IsEmpty)
                {
                    icon.style.backgroundImage = new StyleBackground(StyleKeyword.None);
                    count.text = "";
                    continue;
                }
                v.AddToClassList("inv-rarity-" + s.item.rarity);
                icon.style.backgroundImage = s.item.icon != null ? new StyleBackground(s.item.icon) : new StyleBackground(StyleKeyword.None);
                count.text = s.count > 1 ? s.count.ToString() : (s.item.icon == null ? Short(s.item.Title) : "");
            }
        }

        static string Short(string title) => title.Length <= 3 ? title : title.Substring(0, 3);

        void RebuildSide()
        {
            _side.Clear();
            InventorySlot s = _focus >= 0 && _focus < inventory.SlotCount ? inventory.Slots[_focus] : default;
            if (!s.IsEmpty)
            {
                ItemDefinition it = s.item;
                Label name = ScreenHost.AddLabel(_side, it.Title, "inv-name");
                name.AddToClassList("inv-text-" + it.rarity);
                ScreenHost.AddLabel(_side, $"{UiText.Get("inventory.rarity." + it.rarity, it.rarity)} · {UiText.Get("inventory.category." + it.category, it.category)}", "studio-dim");
                if (!string.IsNullOrEmpty(it.description)) ScreenHost.AddLabel(_side, it.description, "inv-desc");
                foreach (StatValue st in it.stats) ScreenHost.AddLabel(_side, $"{UiText.Get("inventory.stat." + st.stat, st.stat)}  {st.value:+0.##;-0.##}", "studio-label");
                foreach (ItemEffect fx in it.effects)
                {
                    string text = !string.IsNullOrEmpty(fx.ability) ? fx.ability : $"{fx.stat} {fx.amount:+0.##;-0.##}{(fx.duration > 0f ? $" ({fx.duration:0.#}s)" : "")}";
                    ScreenHost.AddLabel(_side, "• " + text, "studio-label");
                }
                ScreenHost.AddLabel(_side, UiText.Format("inventory.weight_value", "Weight {0:0.##} · Value {1:0.##}", it.weight, it.value), "studio-dim");
                int index = _focus;
                if (it.consumable)
                    ScreenHost.AddButton(_side, UiText.Get("inventory.use", "Use"), () => Use(index), "studio-primary");
                if (it.IsEquipment && equipment != null)
                    ScreenHost.AddButton(_side, UiText.Get("inventory.equip", "Equip"), () => equipment.Equip(inventory, index), "studio-primary");
                if (s.count > 1)
                    ScreenHost.AddButton(_side, UiText.Get("inventory.split", "Split stack"), () => inventory.Split(index));
            }
            else
            {
                ScreenHost.AddLabel(_side, UiText.Get("inventory.hint", "Drag items to move them, or press A on one slot and then another."), "studio-dim");
            }
            if (equipment != null && equipment.Equipped.Count > 0)
            {
                ScreenHost.AddLabel(_side, UiText.Get("inventory.equipped", "Equipped"), "inv-heading");
                foreach (EquipSlot e in equipment.Equipped)
                {
                    if (e.item == null) continue;
                    string slot = e.slot;
                    ScreenHost.AddButton(_side, $"{UiText.Get("inventory.slot." + slot, slot)}: {e.item.Title}  ✕", () => equipment.Unequip(slot, inventory));
                }
            }
        }

        void RebuildCrafting()
        {
            _crafting.Clear();
            ItemDatabase db = Database;
            if (db == null || db.recipes.Count == 0)
            {
                ScreenHost.AddLabel(_crafting, UiText.Get("inventory.no_recipes", "No recipes yet — add them in Design/items and build them from the studio's Items tab."), "studio-dim");
                return;
            }
            foreach (RecipeDefinition r in db.recipes)
            {
                if (r == null) continue;
                if (!string.IsNullOrEmpty(r.station) && r.station != station) continue;
                var row = new VisualElement();
                row.AddToClassList("inv-recipe");
                ScreenHost.AddLabel(row, r.Title, "inv-name");
                var parts = new List<string>();
                foreach (ItemAmount i in r.inputs)
                    if (i.item != null) parts.Add($"{Math.Max(1, i.count)} × {i.item.Title} ({inventory.Count(i.item)})");
                ScreenHost.AddLabel(row, string.Join("   ", parts), "studio-dim");
                string blocker = CraftingService.Blocker(r, inventory, station);
                RecipeDefinition recipe = r;
                Button b = ScreenHost.AddButton(row, blocker == null ? UiText.Get("inventory.craft", "Craft") : blocker, () =>
                {
                    CraftingService.Craft(recipe, inventory, station);
                    Refresh();
                }, blocker == null ? "studio-primary" : null);
                b.SetEnabled(blocker == null);
                _crafting.Add(row);
            }
        }

        // ------------------------------------------------------------------ interaction

        void SetFocus(int index)
        {
            if (_focus == index) return;
            _focus = index;
            RebuildSide();
        }

        void Use(int index)
        {
            ItemAmount taken = inventory.TakeFromSlot(index, 1);
            if (taken.item != null) ItemUsed?.Invoke(taken.item);
        }

        void SelectOrPlace(int index)
        {
            if (_selected < 0)
            {
                if (!inventory.Slots[index].IsEmpty) _selected = index;
            }
            else
            {
                int from = _selected;
                _selected = -1;
                inventory.MoveOrSwap(from, index);
            }
            Refresh();
            if (index < _slots.Count) _slots[index].Focus();
        }

        void BeginDrag(int index, PointerDownEvent e)
        {
            if (e.button != 0 || inventory.Slots[index].IsEmpty) return;
            _dragFrom = index;
            _dragPointer = e.pointerId;
            ItemDefinition item = inventory.Slots[index].item;
            _ghost.style.backgroundImage = item.icon != null ? new StyleBackground(item.icon) : new StyleBackground(StyleKeyword.None);
            MoveGhost(e.position);
            ScreenHost.SetVisible(_ghost, true);
            _root.CapturePointer(e.pointerId);
            e.StopPropagation();
        }

        void OnPointerMove(PointerMoveEvent e)
        {
            if (_dragFrom >= 0 && e.pointerId == _dragPointer) MoveGhost(e.position);
        }

        void OnPointerUp(PointerUpEvent e)
        {
            if (_dragFrom < 0 || e.pointerId != _dragPointer) return;
            int from = _dragFrom;
            EndDrag();
            VisualElement hit = _root.panel != null ? _root.panel.Pick(e.position) : null;
            while (hit != null && !(hit.userData is int)) hit = hit.parent;
            if (hit != null && hit.userData is int to && to != from) inventory.MoveOrSwap(from, to);
        }

        void MoveGhost(Vector2 panelPosition)
        {
            Vector2 local = _root.WorldToLocal(panelPosition);
            _ghost.style.left = local.x - 32f;
            _ghost.style.top = local.y - 32f;
        }

        void EndDrag()
        {
            if (_dragPointer >= 0 && _root != null && _root.HasPointerCapture(_dragPointer)) _root.ReleasePointer(_dragPointer);
            _dragFrom = -1;
            _dragPointer = -1;
            ScreenHost.SetVisible(_ghost, false);
        }
    }
}
