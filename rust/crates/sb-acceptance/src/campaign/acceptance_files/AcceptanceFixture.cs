// Strada acceptance harness.
// System-owned: Strada.Brain writes this file and restores the stored bytes before every
// commit and measurement. Edits are reverted and reported.
// It knows no game: it boots build scene 0, reads the game through Strada.Core's contracts,
// and injects input the way a player's device does.
// It imports nothing and spells every type from the root (global::): C# looks a bare name up
// in Strada.Acceptance, Strada and the global namespace first, and code outside this folder
// can declare a type in any of them.

namespace Strada.Acceptance
{
    public abstract class AcceptanceFixture
    {
        protected const float BootSeconds = 30f;
        protected const float SessionStartSeconds = 10f;

#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
        private global::UnityEngine.InputSystem.InputSettings _runInputSettings;
        private global::UnityEngine.InputSystem.InputSettings _projectInputSettingsAsset;
        private global::UnityEngine.InputSystem.InputSettings.EditorInputBehaviorInPlayMode _savedEditorBehavior;
        private global::UnityEngine.InputSystem.InputSettings.BackgroundBehavior _savedBackgroundBehavior;
#endif

        /// <summary>Puts back what Boot() changed for the run; the project's own settings asset is never edited.</summary>
        [global::NUnit.Framework.TearDown]
        public void RestoreHarnessState()
        {
#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            if (_projectInputSettingsAsset != null)
            {
                // The Input System destroys the run's HideAndDontSave copy as it takes the asset back.
                global::UnityEngine.InputSystem.InputSystem.settings = _projectInputSettingsAsset;
            }
            else if (_runInputSettings != null)
            {
                _runInputSettings.editorInputBehaviorInPlayMode = _savedEditorBehavior;
                _runInputSettings.backgroundBehavior = _savedBackgroundBehavior;
            }
            _projectInputSettingsAsset = null;
            _runInputSettings = null;
#endif
        }

        // ------------------------------------------------------------------ time

        /// <summary>Loads build scene 0 and waits until GameBootstrapper.Services is published.</summary>
        protected global::System.Collections.IEnumerator Boot()
        {
#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            // A test run has no focused Game View, and the Input System hands pointer and keyboard
            // events to whatever has focus: without this, every injected tap is dropped (measured).
            if (_runInputSettings == null)
            {
                global::UnityEngine.InputSystem.InputSettings current = global::UnityEngine.InputSystem.InputSystem.settings;
                if (current.hideFlags == global::UnityEngine.HideFlags.HideAndDontSave)
                {
                    // The Input System's own temporary (no settings asset): no file behind it to edit.
                    _runInputSettings = current;
                    _savedEditorBehavior = current.editorInputBehaviorInPlayMode;
                    _savedBackgroundBehavior = current.backgroundBehavior;
                }
                else
                {
                    _projectInputSettingsAsset = current;
                    _runInputSettings = global::UnityEngine.Object.Instantiate(current);
                    _runInputSettings.hideFlags = global::UnityEngine.HideFlags.HideAndDontSave;
                    global::UnityEngine.InputSystem.InputSystem.settings = _runInputSettings;
                }
                _runInputSettings.editorInputBehaviorInPlayMode = global::UnityEngine.InputSystem.InputSettings.EditorInputBehaviorInPlayMode.AllDeviceInputAlwaysGoesToGameView;
                _runInputSettings.backgroundBehavior = global::UnityEngine.InputSystem.InputSettings.BackgroundBehavior.IgnoreFocus;
            }
#endif
            if (global::UnityEngine.SceneManagement.SceneManager.sceneCountInBuildSettings < 1)
                HarnessFault("no-scene", "the build settings list no scene, so there is no entry scene to boot");
            global::UnityEngine.AsyncOperation load = global::UnityEngine.SceneManagement.SceneManager.LoadSceneAsync(0, global::UnityEngine.SceneManagement.LoadSceneMode.Single);
            if (load == null)
                HarnessFault("no-scene", "build scene 0 could not be loaded");
            // Bounded, so a scene that never loads is the harness's fault, not the test's timeout.
            float deadline = global::UnityEngine.Time.realtimeSinceStartup + BootSeconds;
            while (!load.isDone && global::UnityEngine.Time.realtimeSinceStartup < deadline)
                yield return null;
            if (!load.isDone)
                HarnessFault("no-scene", "build scene 0 did not finish loading in " + BootSeconds + " s");
            deadline = global::UnityEngine.Time.realtimeSinceStartup + BootSeconds;
            while (global::Strada.Core.Bootstrap.GameBootstrapper.Services == null && global::UnityEngine.Time.realtimeSinceStartup < deadline)
                yield return null;
            if (global::Strada.Core.Bootstrap.GameBootstrapper.Services == null)
                HarnessFault("no-boot", "GameBootstrapper.Services stayed null for " + BootSeconds + " s after build scene 0 loaded");
            yield return null;
        }

        protected global::System.Collections.IEnumerator Frames(int count)
        {
            for (int i = 0; i < count; i++)
                yield return null;
        }

        /// <summary>Real time: a paused game (timeScale 0) cannot stall the wait.</summary>
        protected global::System.Collections.IEnumerator Seconds(float seconds)
        {
            float end = global::UnityEngine.Time.realtimeSinceStartup + seconds;
            while (global::UnityEngine.Time.realtimeSinceStartup < end)
                yield return null;
        }

        /// <summary>Waits until the condition holds or the time runs out; it never fails by itself.</summary>
        protected global::System.Collections.IEnumerator Until(global::System.Func<bool> condition, float timeoutSeconds = 10f)
        {
            float end = global::UnityEngine.Time.realtimeSinceStartup + timeoutSeconds;
            while (!condition() && global::UnityEngine.Time.realtimeSinceStartup < end)
                yield return null;
        }

        // --------------------------------------------------------- reading the game

        /// <summary>The game's play-through driver, read-only: what it reports, never what it does.</summary>
        protected sealed class PlaythroughView
        {
            private readonly global::Strada.Core.Play.IPlaythroughDriver _driver;
            internal PlaythroughView(global::Strada.Core.Play.IPlaythroughDriver driver) { _driver = driver; }
            public string Phase { get { return _driver.Phase; } }
            public global::Strada.Core.Play.PlaythroughOutcome Outcome { get { return _driver.Outcome; } }
            public bool IsSessionActive { get { return _driver.IsSessionActive; } }
        }

        protected PlaythroughView Driver { get { return new PlaythroughView(ResolveDriver()); } }

        /// <summary>Starts a session for a check whose subject is not how play starts.</summary>
        protected global::System.Collections.IEnumerator StartSessionForSetup(int index)
        {
            global::Strada.Core.Play.IPlaythroughDriver driver = ResolveDriver();
            global::NUnit.Framework.Assert.That(driver.StartSession(index), global::NUnit.Framework.Is.True, "the game refused StartSession(" + index + ")");
            float end = global::UnityEngine.Time.realtimeSinceStartup + SessionStartSeconds;
            while (!driver.IsSessionActive && global::UnityEngine.Time.realtimeSinceStartup < end)
                yield return null;
            global::NUnit.Framework.Assert.That(driver.IsSessionActive, global::NUnit.Framework.Is.True, "no session was active " + SessionStartSeconds + " s after StartSession(" + index + ")");
        }

        protected T Service<T>() where T : class
        {
            if (global::Strada.Core.Bootstrap.GameBootstrapper.Services == null)
                HarnessFault("no-boot", "GameBootstrapper.Services is null: the game is not booted");
            T service;
            if (!global::Strada.Core.Bootstrap.GameBootstrapper.Services.TryGet(out service) || service == null)
                HarnessFault("no-service", "the game registers no " + typeof(T).FullName);
            return service;
        }

        protected bool AnyAudioPlaying()
        {
#if STRADA_ACCEPTANCE_AUDIO
            foreach (global::UnityEngine.AudioSource source in global::UnityEngine.Object.FindObjectsByType<global::UnityEngine.AudioSource>(global::UnityEngine.FindObjectsSortMode.None))
                if (source != null && source.isPlaying)
                    return true;
#endif
            return false;
        }

        /// <summary>Active root canvases, their active children, and active UI documents, by name.</summary>
        protected global::System.Collections.Generic.IReadOnlyList<string> ActiveScreens()
        {
            global::System.Collections.Generic.List<string> names = new global::System.Collections.Generic.List<string>();
#if STRADA_ACCEPTANCE_UI_MODULE
            foreach (global::UnityEngine.Canvas canvas in global::UnityEngine.Object.FindObjectsByType<global::UnityEngine.Canvas>(global::UnityEngine.FindObjectsSortMode.None))
            {
                if (canvas == null || !canvas.isActiveAndEnabled || !canvas.isRootCanvas)
                    continue;
                names.Add(canvas.gameObject.name);
                global::UnityEngine.Transform root = canvas.transform;
                for (int i = 0; i < root.childCount; i++)
                {
                    global::UnityEngine.GameObject child = root.GetChild(i).gameObject;
                    if (child.activeInHierarchy)
                        names.Add(child.name);
                }
            }
#endif
#if STRADA_ACCEPTANCE_UIELEMENTS
            foreach (global::UnityEngine.UIElements.UIDocument document in global::UnityEngine.Object.FindObjectsByType<global::UnityEngine.UIElements.UIDocument>(global::UnityEngine.FindObjectsSortMode.None))
                if (document != null && document.isActiveAndEnabled)
                    names.Add(document.gameObject.name);
#endif
            names.Sort(global::System.StringComparer.Ordinal);
            return names;
        }

        // ------------------------------------------------------------------ input

        /// <summary>"input-system" (device events), "event-system" (EventSystem pointer events) or "none".</summary>
        protected string InputInjectable { get { return CurrentRoute(); } }

        protected global::System.Collections.IEnumerator TapViewport(float x, float y)
        {
            return TapScreen(new global::UnityEngine.Vector2(x * global::UnityEngine.Screen.width, y * global::UnityEngine.Screen.height));
        }

        protected global::System.Collections.IEnumerator TapScreen(global::UnityEngine.Vector2 position)
        {
            RequireInputRoute("TapScreen");
            DeviceHover(position);
            yield return null;
            DevicePointer(position, global::UnityEngine.Vector2.zero, true, PointerStage.Begin);
            object ui = UiBegin(position);
            yield return null;
            DevicePointer(position, global::UnityEngine.Vector2.zero, false, PointerStage.End);
            UiEnd(ui, position);
            yield return null;
            yield return null;
        }

        protected global::System.Collections.IEnumerator TapObject(string name)
        {
            global::UnityEngine.GameObject target = global::UnityEngine.GameObject.Find(name);
            if (target == null)
                global::NUnit.Framework.Assert.Fail("TapObject: no active GameObject is named '" + name + "'");
            return TapObject(target);
        }

        protected global::System.Collections.IEnumerator TapObject(global::UnityEngine.Component target)
        {
            if (target == null)
                global::NUnit.Framework.Assert.Fail("TapObject: the target is null or destroyed");
            return TapObject(target.gameObject);
        }

        protected global::System.Collections.IEnumerator TapObject(global::UnityEngine.GameObject target)
        {
            if (target == null)
                global::NUnit.Framework.Assert.Fail("TapObject: the target is null or destroyed");
            if (!target.activeInHierarchy)
                global::NUnit.Framework.Assert.Fail("TapObject: " + target.name + " is not active");
            global::UnityEngine.Vector2 point;
            string why;
            if (!ScreenPointOf(target, out point, out why))
                global::NUnit.Framework.Assert.Fail("TapObject: " + target.name + " " + why);
            return TapScreen(point);
        }

        protected global::System.Collections.IEnumerator Drag(global::UnityEngine.Vector2 from, global::UnityEngine.Vector2 to, float seconds = 0.25f)
        {
            RequireInputRoute("Drag");
            DeviceHover(from);
            yield return null;
            DevicePointer(from, global::UnityEngine.Vector2.zero, true, PointerStage.Begin);
            object ui = UiBegin(from);
            yield return null;
            int steps = global::UnityEngine.Mathf.Max(2, global::UnityEngine.Mathf.CeilToInt(seconds * 30f));
            float start = global::UnityEngine.Time.realtimeSinceStartup;
            global::UnityEngine.Vector2 last = from;
            for (int i = 1; i <= steps; i++)
            {
                global::UnityEngine.Vector2 point = global::UnityEngine.Vector2.Lerp(from, to, (float)i / steps);
                DevicePointer(point, point - last, true, PointerStage.Move);
                UiMove(ui, point);
                last = point;
                float stepEnd = start + seconds * i / steps;
                do
                    yield return null;
                while (global::UnityEngine.Time.realtimeSinceStartup < stepEnd);
            }
            DevicePointer(to, global::UnityEngine.Vector2.zero, false, PointerStage.End);
            UiEnd(ui, to);
            yield return null;
            yield return null;
        }

        /// <summary>Presses and releases a keyboard key, by UnityEngine.InputSystem.Key name.</summary>
        protected global::System.Collections.IEnumerator Press(string key)
        {
#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            global::UnityEngine.InputSystem.Key parsed;
            if (!global::System.Enum.TryParse(key, true, out parsed) || parsed == global::UnityEngine.InputSystem.Key.None)
                HarnessFault("no-input-route", "Press('" + key + "'): not a UnityEngine.InputSystem.Key name");
            global::UnityEngine.InputSystem.Keyboard keyboard = Enabled(global::UnityEngine.InputSystem.Keyboard.current != null ? global::UnityEngine.InputSystem.Keyboard.current : global::UnityEngine.InputSystem.InputSystem.AddDevice<global::UnityEngine.InputSystem.Keyboard>());
            global::UnityEngine.InputSystem.InputSystem.QueueStateEvent(keyboard, new global::UnityEngine.InputSystem.LowLevel.KeyboardState(parsed));
            yield return null;
            global::UnityEngine.InputSystem.InputSystem.QueueStateEvent(keyboard, new global::UnityEngine.InputSystem.LowLevel.KeyboardState());
            yield return null;
            yield return null;
#elif STRADA_ACCEPTANCE_UGUI
            global::UnityEngine.EventSystems.EventSystem events = global::UnityEngine.EventSystems.EventSystem.current;
            if (events == null)
                HarnessFault("no-input-route", "Press('" + key + "'): no Input System, and no EventSystem in the scene");
            string name = key.Trim().ToLowerInvariant();
            global::UnityEngine.GameObject selected = events.currentSelectedGameObject;
            if (name == "enter" || name == "return" || name == "space" || name == "submit")
            {
                if (selected != null)
                    global::UnityEngine.EventSystems.ExecuteEvents.Execute(selected, new global::UnityEngine.EventSystems.BaseEventData(events), global::UnityEngine.EventSystems.ExecuteEvents.submitHandler);
            }
            else if (name == "escape" || name == "cancel")
            {
                if (selected != null)
                    global::UnityEngine.EventSystems.ExecuteEvents.Execute(selected, new global::UnityEngine.EventSystems.BaseEventData(events), global::UnityEngine.EventSystems.ExecuteEvents.cancelHandler);
            }
            else
                HarnessFault("no-input-route", "Press('" + key + "'): without the Input System only Enter/Space (submit) and Escape (cancel) reach the selected UI element");
            yield return null;
            yield return null;
#else
            HarnessFault("no-input-route", "Press('" + key + "'): this project has neither the Input System package nor uGUI");
            yield break;
#endif
        }

        // --------------------------------------------------------------- internals

        private static void HarnessFault(string code, string detail)
        {
            global::NUnit.Framework.Assert.Fail("[strada-acceptance:" + code + "] " + detail);
        }

        private static global::Strada.Core.Play.IPlaythroughDriver ResolveDriver()
        {
            if (global::Strada.Core.Bootstrap.GameBootstrapper.Services == null)
                HarnessFault("no-boot", "GameBootstrapper.Services is null: the game is not booted");
            global::Strada.Core.Play.IPlaythroughDriver driver;
            if (!global::Strada.Core.Bootstrap.GameBootstrapper.Services.TryGet(out driver) || driver == null)
                HarnessFault("no-driver", "the game registers no Strada.Core.Play.IPlaythroughDriver");
            return driver;
        }

        private static string CurrentRoute()
        {
#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            return "input-system";
#elif STRADA_ACCEPTANCE_UGUI
            return global::UnityEngine.EventSystems.EventSystem.current != null ? "event-system" : "none";
#else
            return "none";
#endif
        }

        private static void RequireInputRoute(string what)
        {
            if (CurrentRoute() == "none")
                HarnessFault("no-input-route", what + ": no input can be injected: the project has no Input System package with the new input handling enabled, and the scene has no EventSystem");
        }

        private static bool OnScreen(global::UnityEngine.Vector2 point, out string why)
        {
            if (point.x < 0f || point.y < 0f || point.x > global::UnityEngine.Screen.width || point.y > global::UnityEngine.Screen.height)
            {
                why = "is off screen at (" + point.x + ", " + point.y + ") on a " + global::UnityEngine.Screen.width + "x" + global::UnityEngine.Screen.height + " screen";
                return false;
            }
            why = null;
            return true;
        }

        private static bool ScreenPointOf(global::UnityEngine.GameObject target, out global::UnityEngine.Vector2 point, out string why)
        {
#if STRADA_ACCEPTANCE_UI_MODULE
            global::UnityEngine.RectTransform rect = target.transform as global::UnityEngine.RectTransform;
            global::UnityEngine.Canvas canvas = rect != null ? target.GetComponentInParent<global::UnityEngine.Canvas>() : null;
            if (canvas != null)
            {
                global::UnityEngine.Canvas root = canvas.rootCanvas;
                global::UnityEngine.Camera uiCamera = null;
                if (root.renderMode != global::UnityEngine.RenderMode.ScreenSpaceOverlay)
                    uiCamera = root.worldCamera != null ? root.worldCamera : global::UnityEngine.Camera.main;
                point = global::UnityEngine.RectTransformUtility.WorldToScreenPoint(uiCamera, rect.TransformPoint(rect.rect.center));
                return OnScreen(point, out why);
            }
#endif
            global::UnityEngine.Camera camera = global::UnityEngine.Camera.main;
            if (camera == null)
            {
                point = global::UnityEngine.Vector2.zero;
                why = "has no screen position: no camera is tagged MainCamera";
                return false;
            }
            global::UnityEngine.Vector3 world = target.transform.position;
            global::UnityEngine.Renderer renderer = target.GetComponentInChildren<global::UnityEngine.Renderer>();
            if (renderer != null)
                world = renderer.bounds.center;
#if STRADA_ACCEPTANCE_PHYSICS
            else if (target.GetComponentInChildren<global::UnityEngine.Collider>() != null)
                world = target.GetComponentInChildren<global::UnityEngine.Collider>().bounds.center;
#endif
#if STRADA_ACCEPTANCE_PHYSICS2D
            else if (target.GetComponentInChildren<global::UnityEngine.Collider2D>() != null)
                world = target.GetComponentInChildren<global::UnityEngine.Collider2D>().bounds.center;
#endif
            global::UnityEngine.Vector3 screen = camera.WorldToScreenPoint(world);
            if (screen.z < 0f)
            {
                point = global::UnityEngine.Vector2.zero;
                why = "is behind the main camera";
                return false;
            }
            point = new global::UnityEngine.Vector2(screen.x, screen.y);
            return OnScreen(point, out why);
        }

        private enum PointerStage { Begin, Move, End }

#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
        /// <summary>The touchscreen when it is the only pointer, else the mouse (one is added in a headless run).</summary>
        private static global::UnityEngine.InputSystem.Pointer InjectionPointer()
        {
            if (global::UnityEngine.InputSystem.Touchscreen.current != null && global::UnityEngine.InputSystem.Mouse.current == null)
                return Enabled(global::UnityEngine.InputSystem.Touchscreen.current);
            return Enabled(global::UnityEngine.InputSystem.Mouse.current != null ? (global::UnityEngine.InputSystem.Pointer)global::UnityEngine.InputSystem.Mouse.current : global::UnityEngine.InputSystem.InputSystem.AddDevice<global::UnityEngine.InputSystem.Mouse>());
        }

        /// <summary>A device disabled while the run had no focus ignores the events queued for it.</summary>
        private static T Enabled<T>(T device) where T : global::UnityEngine.InputSystem.InputDevice
        {
            if (!device.enabled)
                global::UnityEngine.InputSystem.InputSystem.EnableDevice(device);
            return device;
        }
#endif

        private static void DeviceHover(global::UnityEngine.Vector2 position)
        {
#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            global::UnityEngine.InputSystem.Mouse mouse = InjectionPointer() as global::UnityEngine.InputSystem.Mouse;
            if (mouse != null)
                global::UnityEngine.InputSystem.InputSystem.QueueStateEvent(mouse, new global::UnityEngine.InputSystem.LowLevel.MouseState { position = position });
#endif
        }

        private static void DevicePointer(global::UnityEngine.Vector2 position, global::UnityEngine.Vector2 delta, bool pressed, PointerStage stage)
        {
#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            global::UnityEngine.InputSystem.Pointer pointer = InjectionPointer();
            global::UnityEngine.InputSystem.Touchscreen touch = pointer as global::UnityEngine.InputSystem.Touchscreen;
            if (touch != null)
            {
                global::UnityEngine.InputSystem.TouchPhase phase = stage == PointerStage.Begin ? global::UnityEngine.InputSystem.TouchPhase.Began
                    : stage == PointerStage.Move ? global::UnityEngine.InputSystem.TouchPhase.Moved
                    : global::UnityEngine.InputSystem.TouchPhase.Ended;
                global::UnityEngine.InputSystem.InputSystem.QueueStateEvent(touch, new global::UnityEngine.InputSystem.LowLevel.TouchState { touchId = 1, phase = phase, position = position, delta = delta });
                return;
            }
            global::UnityEngine.InputSystem.InputSystem.QueueStateEvent((global::UnityEngine.InputSystem.Mouse)pointer, new global::UnityEngine.InputSystem.LowLevel.MouseState { position = position, delta = delta }.WithButton(global::UnityEngine.InputSystem.LowLevel.MouseButton.Left, pressed));
#endif
        }

#if STRADA_ACCEPTANCE_UGUI
        private sealed class UiPress
        {
            public global::UnityEngine.EventSystems.PointerEventData Data;
            public global::UnityEngine.GameObject Target;
        }

        private static global::UnityEngine.GameObject RaycastTop(global::UnityEngine.EventSystems.EventSystem events, global::UnityEngine.EventSystems.PointerEventData data)
        {
            if (events == null)
                return null;
            global::System.Collections.Generic.List<global::UnityEngine.EventSystems.RaycastResult> hits = new global::System.Collections.Generic.List<global::UnityEngine.EventSystems.RaycastResult>();
            events.RaycastAll(data, hits);
            if (hits.Count == 0)
                return null;
            data.pointerCurrentRaycast = hits[0];
            return hits[0].gameObject;
        }

        private static bool UiNeedsDirectEvents()
        {
            global::UnityEngine.EventSystems.EventSystem events = global::UnityEngine.EventSystems.EventSystem.current;
            if (events == null)
                return false;
#if STRADA_ACCEPTANCE_INPUT_SYSTEM && ENABLE_INPUT_SYSTEM
            // Device events reach the UI only through the Input System's own UI module.
            return !(events.currentInputModule is global::UnityEngine.InputSystem.UI.InputSystemUIInputModule);
#else
            return true;
#endif
        }
#endif

        private static object UiBegin(global::UnityEngine.Vector2 position)
        {
#if STRADA_ACCEPTANCE_UGUI
            if (!UiNeedsDirectEvents())
                return null;
            global::UnityEngine.EventSystems.EventSystem events = global::UnityEngine.EventSystems.EventSystem.current;
            global::UnityEngine.EventSystems.PointerEventData data = new global::UnityEngine.EventSystems.PointerEventData(events)
            {
                position = position,
                pressPosition = position,
                button = global::UnityEngine.EventSystems.PointerEventData.InputButton.Left,
                eligibleForClick = true,
                clickCount = 1,
            };
            global::UnityEngine.GameObject target = RaycastTop(events, data);
            if (target == null)
                return null;
            data.pointerPressRaycast = data.pointerCurrentRaycast;
            global::UnityEngine.EventSystems.ExecuteEvents.ExecuteHierarchy(target, data, global::UnityEngine.EventSystems.ExecuteEvents.pointerEnterHandler);
            global::UnityEngine.GameObject pressed = global::UnityEngine.EventSystems.ExecuteEvents.ExecuteHierarchy(target, data, global::UnityEngine.EventSystems.ExecuteEvents.pointerDownHandler);
            data.pointerPress = pressed != null ? pressed : global::UnityEngine.EventSystems.ExecuteEvents.GetEventHandler<global::UnityEngine.EventSystems.IPointerClickHandler>(target);
            data.rawPointerPress = target;
            data.pointerDrag = global::UnityEngine.EventSystems.ExecuteEvents.GetEventHandler<global::UnityEngine.EventSystems.IDragHandler>(target);
            if (data.pointerDrag != null)
                global::UnityEngine.EventSystems.ExecuteEvents.Execute(data.pointerDrag, data, global::UnityEngine.EventSystems.ExecuteEvents.initializePotentialDrag);
            return new UiPress { Data = data, Target = target };
#else
            return null;
#endif
        }

        private static void UiMove(object state, global::UnityEngine.Vector2 position)
        {
#if STRADA_ACCEPTANCE_UGUI
            UiPress press = state as UiPress;
            if (press == null)
                return;
            global::UnityEngine.EventSystems.PointerEventData data = press.Data;
            data.delta = position - data.position;
            data.position = position;
            if (data.pointerDrag == null)
                return;
            if (!data.dragging)
            {
                global::UnityEngine.EventSystems.ExecuteEvents.Execute(data.pointerDrag, data, global::UnityEngine.EventSystems.ExecuteEvents.beginDragHandler);
                data.dragging = true;
                data.eligibleForClick = false;
            }
            global::UnityEngine.EventSystems.ExecuteEvents.Execute(data.pointerDrag, data, global::UnityEngine.EventSystems.ExecuteEvents.dragHandler);
#endif
        }

        private static void UiEnd(object state, global::UnityEngine.Vector2 position)
        {
#if STRADA_ACCEPTANCE_UGUI
            UiPress press = state as UiPress;
            if (press == null)
                return;
            global::UnityEngine.EventSystems.PointerEventData data = press.Data;
            data.position = position;
            if (data.pointerPress != null)
                global::UnityEngine.EventSystems.ExecuteEvents.Execute(data.pointerPress, data, global::UnityEngine.EventSystems.ExecuteEvents.pointerUpHandler);
            global::UnityEngine.GameObject clicked = global::UnityEngine.EventSystems.ExecuteEvents.GetEventHandler<global::UnityEngine.EventSystems.IPointerClickHandler>(press.Target);
            if (data.eligibleForClick && clicked != null && clicked == data.pointerPress)
                global::UnityEngine.EventSystems.ExecuteEvents.Execute(clicked, data, global::UnityEngine.EventSystems.ExecuteEvents.pointerClickHandler);
            if (data.dragging && data.pointerDrag != null)
            {
                global::UnityEngine.GameObject over = RaycastTop(global::UnityEngine.EventSystems.EventSystem.current, data);
                if (over != null)
                    global::UnityEngine.EventSystems.ExecuteEvents.ExecuteHierarchy(over, data, global::UnityEngine.EventSystems.ExecuteEvents.dropHandler);
                global::UnityEngine.EventSystems.ExecuteEvents.Execute(data.pointerDrag, data, global::UnityEngine.EventSystems.ExecuteEvents.endDragHandler);
            }
            global::UnityEngine.EventSystems.ExecuteEvents.ExecuteHierarchy(press.Target, data, global::UnityEngine.EventSystems.ExecuteEvents.pointerExitHandler);
#endif
        }
    }
}
