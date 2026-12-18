using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace RuneShot.Verification
{
    public static partial class Native
    {
        [StructLayout(LayoutKind.Sequential)]
        public struct Point
        {
            public int X, Y;
            public Point(int x, int y) { X = x; Y = y; }
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct Rect
        {
            public int Left, Top, Right, Bottom;
            public Rect(int left, int top, int right, int bottom)
            {
                Left = left; Top = top; Right = right; Bottom = bottom;
            }
            public int Width { get { return Right - Left; } }
            public int Height { get { return Bottom - Top; } }
        }

        public sealed class DragResult
        {
            public int Width, Height, Samples, DistinctSizes, BlackSamples;
            public double LongestBlackMs;
        }

        public sealed class HoverResult
        {
            public double Milliseconds;
            public uint Before, Visible;
        }

        [DllImport("user32.dll")] private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool ClientToScreen(IntPtr hwnd, ref Point point);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool ScreenToClient(IntPtr hwnd, ref Point point);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool PostMessage(IntPtr hwnd, uint message, UIntPtr wParam, IntPtr lParam);
        [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern bool BringWindowToTop(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint caller, uint target, bool attach);
        [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
        [DllImport("user32.dll")] private static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
        [DllImport("user32.dll")] private static extern IntPtr WindowFromPoint(Point point);
        [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
        private delegate bool WindowVisitor(IntPtr hwnd, IntPtr context);
        [DllImport("user32.dll")] private static extern bool EnumChildWindows(IntPtr window, WindowVisitor callback, IntPtr context);
        [DllImport("user32.dll")] private static extern int GetDlgCtrlID(IntPtr window);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr window, StringBuilder name, int capacity);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr window, StringBuilder text, int capacity);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr wParam, string text);
        [DllImport("user32.dll")] private static extern int GetMenuItemCount(IntPtr menu);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetMenuString(IntPtr menu, uint item, StringBuilder label, int capacity, uint flags);
        [DllImport("user32.dll")] private static extern bool GetMenuItemRect(IntPtr window, IntPtr menu, uint item, out Rect bounds);
        [DllImport("user32.dll")] private static extern bool EnumWindows(WindowVisitor visitor, IntPtr context);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
        [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
        [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr hwnd);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string className, string title);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);
        [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
        [DllImport("user32.dll", SetLastError = true)] private static extern bool SetCursorPos(int x, int y);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool GetCursorPos(out Point point);
        [DllImport("user32.dll")] private static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
        [DllImport("user32.dll")] private static extern IntPtr GetDC(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern int ReleaseDC(IntPtr hwnd, IntPtr dc);
        [DllImport("gdi32.dll")] private static extern uint GetPixel(IntPtr dc, int x, int y);

        [DllImport("user32.dll")] private static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
        [DllImport("gdi32.dll")] private static extern IntPtr CreateCompatibleDC(IntPtr dc);
        [DllImport("gdi32.dll")] private static extern IntPtr CreateCompatibleBitmap(IntPtr dc, int width, int height);
        [DllImport("gdi32.dll")] private static extern IntPtr SelectObject(IntPtr dc, IntPtr obj);
        [DllImport("gdi32.dll")] private static extern bool DeleteDC(IntPtr dc);
        [DllImport("gdi32.dll")] private static extern bool DeleteObject(IntPtr obj);

        private const uint LeftDown = 0x0002;
        private const uint LeftUp = 0x0004;
        private const uint Root = 2;

        public static void UsePhysicalPixels()
        {
            SetThreadDpiAwarenessContext(new IntPtr(-4));
        }

        public static int Owner(IntPtr hwnd)
        {
            uint pid;
            GetWindowThreadProcessId(hwnd, out pid);
            return (int)pid;
        }

        public static IntPtr Foreground() { return GetForegroundWindow(); }

        public static IntPtr[] Windows(int pid)
        {
            var windows = new List<IntPtr>();
            EnumWindows((handle, context) => {
                if (Owner(handle) == pid && IsWindowVisible(handle)) windows.Add(handle);
                return true;
            }, IntPtr.Zero);
            return windows.ToArray();
        }

        public static void Focus(IntPtr hwnd)
        {
            if (GetForegroundWindow() == hwnd) return;
            uint ignored;
            uint foreground = GetWindowThreadProcessId(GetForegroundWindow(), out ignored);
            uint current = GetCurrentThreadId();
            bool attached = foreground != 0 && foreground != current && AttachThreadInput(current, foreground, true);
            try
            {
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
            }
            finally
            {
                if (attached) AttachThreadInput(current, foreground, false);
            }
            Thread.Sleep(90);
            if (GetForegroundWindow() != hwnd)
                throw new InvalidOperationException("The fixture could not take focus. Use an unlocked desktop and leave the mouse and keyboard idle.");
        }

        private static IntPtr OwnedTray(int pid)
        {
            // Rune registers this message-only window for the Shell_NotifyIcon callback.
            IntPtr tray = IntPtr.Zero;
            while ((tray = FindWindowEx(new IntPtr(-3), tray, "RuneTray", null)) != IntPtr.Zero)
                if (Owner(tray) == pid) return tray;
            return IntPtr.Zero;
        }

        public static bool ActivateTray(int pid, bool contextMenu = false)
        {
            IntPtr tray = OwnedTray(pid);
            if (tray == IntPtr.Zero) return false;
            if (!PostMessage(tray, 0x8001, new UIntPtr(1), new IntPtr(contextMenu ? 0x0205 : 0x0202)))
                throw new Win32Exception();
            return true;
        }

        // The native tray popup can appear as an empty pane in UI Automation.
        public static bool ClickTrayItem(int pid, string label)
        {
            const uint MN_GETHMENU = 0x01E1, MF_BYPOSITION = 0x0400;
            foreach (IntPtr window in Windows(pid))
            {
                var name = new StringBuilder(128);
                GetClassName(window, name, name.Capacity);
                if (name.ToString() != "#32768") continue;
                IntPtr menu = SendMessage(window, MN_GETHMENU, IntPtr.Zero, null);
                int count = GetMenuItemCount(menu);
                for (uint i = 0; i < count; i++)
                {
                    GetMenuString(menu, i, name, name.Capacity, MF_BYPOSITION);
                    if (name.ToString() != label || !GetMenuItemRect(IntPtr.Zero, menu, i, out Rect bounds)) continue;
                    Click(pid, new Point(bounds.Left + bounds.Width / 2, bounds.Top + bounds.Height / 2));
                    return true;
                }
            }
            return false;
        }

        public static void CloseTray(int pid)
        {
            IntPtr tray = OwnedTray(pid);
            if (tray != IntPtr.Zero) PostMessage(tray, 0x0010, UIntPtr.Zero, IntPtr.Zero);
        }

        public static void MoveOwnedWindow(int pid, IntPtr hwnd, int x, int y)
        {
            if (Owner(hwnd) != pid)
                throw new InvalidOperationException("The window belongs to another process.");
            if (!SetWindowPos(hwnd, IntPtr.Zero, x, y, 0, 0, 0x0015))
                throw new Win32Exception();
        }

        public static void RequestMaximized(int pid, IntPtr hwnd, bool maximized)
        {
            if (Owner(hwnd) != pid)
                throw new InvalidOperationException("The window belongs to another process.");
            if (!PostMessage(hwnd, 0x0112, new UIntPtr(maximized ? 0xf030u : 0xf120u), IntPtr.Zero))
                throw new Win32Exception();
        }

        public static Rect Outer(IntPtr hwnd)
        {
            Rect rect;
            if (!GetWindowRect(hwnd, out rect)) throw new Win32Exception();
            return rect;
        }

        public static Rect Client(IntPtr hwnd)
        {
            Rect rect;
            if (!GetClientRect(hwnd, out rect)) throw new Win32Exception();
            return rect;
        }

        public static Point Screen(IntPtr hwnd, Point point)
        {
            if (!ClientToScreen(hwnd, ref point)) throw new Win32Exception();
            return point;
        }

        public static void Move(Point point)
        {
            if (!SetCursorPos(point.X, point.Y)) throw new Win32Exception();
        }

        private static void RequirePoint(IntPtr hwnd, Point point)
        {
            if (GetForegroundWindow() != hwnd ||
                GetAncestor(WindowFromPoint(point), Root) != hwnd)
                throw new InvalidOperationException("The fixture lost focus or its test point was covered.");
        }

        private static void RequireCursor(IntPtr hwnd, Point point)
        {
            Point actual;
            if (!GetCursorPos(out actual)) throw new Win32Exception();
            IntPtr focused = GetForegroundWindow();
            // Keep the drag on the owned window while tolerating minor pointer jitter.
            // The caller still requires the exact final client dimensions.
            if (focused != hwnd || Math.Abs(actual.X - point.X) > 4 || Math.Abs(actual.Y - point.Y) > 4)
                throw new InvalidOperationException(String.Format(
                    "Expected window {0} at ({1},{2}); foreground is {3} and cursor is at ({4},{5}).",
                    hwnd, point.X, point.Y, focused, actual.X, actual.Y));
        }

        public static void Click(int pid, Point point)
        {
            if (Owner(WindowFromPoint(point)) != pid)
                throw new InvalidOperationException("Refusing to click outside the test process.");
            Move(point);
            mouse_event(LeftDown, 0, 0, 0, UIntPtr.Zero);
            mouse_event(LeftUp, 0, 0, 0, UIntPtr.Zero);
        }

        public static IntPtr DragOwnedWindow(int pid, Point from, Point to)
        {
            IntPtr window = GetAncestor(WindowFromPoint(from), Root);
            if (Owner(window) != pid)
                throw new InvalidOperationException("Refusing to drag a window outside the test process.");
            Move(from);
            Thread.Sleep(45);
            mouse_event(LeftDown, 0, 0, 0, UIntPtr.Zero);
            try
            {
                Thread.Sleep(150);
                for (int step = 1; step <= 8; step++)
                {
                    Move(new Point(from.X + (to.X - from.X) * step / 8,
                        from.Y + (to.Y - from.Y) * step / 8));
                    Thread.Sleep(36);
                }
            }
            finally
            {
                mouse_event(LeftUp, 0, 0, 0, UIntPtr.Zero);
            }
            return window;
        }

        // Exercise the test window's native input handler without moving the desktop cursor.
        public static void DragOwnedClient(int pid, IntPtr window, Point from, Point to)
        {
            if (Owner(window) != pid) throw new InvalidOperationException("Unexpected test window owner.");
            var rect = Client(window);
            IntPtr Coordinates(Point point)
            {
                if (!ScreenToClient(window, ref point)) throw new Win32Exception();
                if (point.X < 0 || point.Y < 0 || point.X >= rect.Width || point.Y >= rect.Height)
                    throw new InvalidOperationException("The test point is outside the editor.");
                return new IntPtr((point.Y << 16) | (point.X & 0xffff));
            }
            var start = Coordinates(from);
            var end = Coordinates(to);
            if (!PostMessage(window, 0x0200, UIntPtr.Zero, start) ||
                !PostMessage(window, 0x0201, new UIntPtr(1), start) ||
                (start != end && !PostMessage(window, 0x0200, new UIntPtr(1), end)) ||
                !PostMessage(window, 0x0202, UIntPtr.Zero, end)) throw new Win32Exception();
        }

        // Rune logs frames on the same Windows performance-counter timebase, in nanoseconds.
        public static long ClickOwnedButton(int pid, IntPtr window, Point point)
        {
            if (Owner(window) != pid || !ScreenToClient(window, ref point))
                throw new InvalidOperationException("Expected a button inside the owned editor.");
            var bounds = Client(window);
            if (point.X < 0 || point.Y < 0 || point.X >= bounds.Width || point.Y >= bounds.Height)
                throw new InvalidOperationException("The button is outside the editor.");
            var position = new IntPtr((point.Y << 16) | (point.X & 0xffff));
            if (!PostMessage(window, 0x0200, UIntPtr.Zero, position)) throw new Win32Exception();
            Thread.Sleep(12);
            if (!PostMessage(window, 0x0201, new UIntPtr(1), position)) throw new Win32Exception();
            Thread.Sleep(28);
            long released = ClockNanoseconds();
            if (!PostMessage(window, 0x0202, UIntPtr.Zero, position)) throw new Win32Exception();
            return released;
        }

        public static long ClockNanoseconds()
        {
            long ticks = Stopwatch.GetTimestamp(), frequency = Stopwatch.Frequency;
            return ticks / frequency * 1000000000 + ticks % frequency * 1000000000 / frequency;
        }

        public static void SweepOwnedCanvas(int pid, IntPtr window, Point from, Point to, bool drawing)
        {
            if (Owner(window) != pid || !ScreenToClient(window, ref from) || !ScreenToClient(window, ref to))
                throw new InvalidOperationException("Expected input inside the owned editor.");
            var rect = Client(window);
            IntPtr Position(int x, int y)
            {
                if (x < 0 || y < 0 || x >= rect.Width || y >= rect.Height)
                    throw new InvalidOperationException("Canvas sample outside the test window.");
                return new IntPtr((y << 16) | (x & 0xffff));
            }
            void Post(uint message, bool held, IntPtr point)
            {
                if (!PostMessage(window, message, new UIntPtr(held ? 1u : 0u), point))
                    throw new Win32Exception();
            }
            const int samples = 180, hz = 120;
            Post(0x0200, false, Position(from.X, from.Y));
            if (drawing) Post(0x0201, true, Position(from.X, from.Y));
            long start = Stopwatch.GetTimestamp();
            for (int i = 1; i <= samples; i++)
            {
                // Keep the producer independent of the editor's frame loop and mouse coalescing.
                long due = start + i * Stopwatch.Frequency / hz;
                while (Stopwatch.GetTimestamp() < due) Thread.Sleep(1);
                double t = (double)i / samples;
                int x = from.X + (int)Math.Round(t * (to.X - from.X));
                int y = from.Y + (int)Math.Round(t * (to.Y - from.Y) + 10 * Math.Sin(4 * Math.PI * t));
                Post(0x0200, drawing, Position(x, y));
            }
            if (drawing) Post(0x0202, false, Position(to.X, to.Y));
        }

        // PrintWindow includes the DWM-composed DXGI client. GetDC(window) can keep showing the
        // launch frame even while the GPU presents new frames. Retain one bitmap for the case.
        public struct HistoryObservation
        {
            public long PostedNs, ObservedNs;
            public double Milliseconds { get { return (ObservedNs - PostedNs) / 1e6; } }
        }

        public sealed class CanvasCompositionSample : IDisposable
        {
            private readonly int pid;
            private readonly IntPtr window;
            private readonly Point sample;
            private IntPtr dc, bitmap, previous;
            // The caller can copy this captured frame before disposal for failure evidence.
            public IntPtr CapturedBitmap { get { return bitmap; } }

            public CanvasCompositionSample(int pid, IntPtr window, Point screen)
            {
                if (Owner(window) != pid || !ScreenToClient(window, ref screen))
                    throw new InvalidOperationException("Expected a point in the owned editor.");
                var rect = Client(window);
                if (screen.X < 0 || screen.Y < 0 || screen.X >= rect.Width || screen.Y >= rect.Height)
                    throw new InvalidOperationException("Sample is outside the owned client.");
                this.pid = pid;
                this.window = window;
                sample = screen;
                IntPtr source = GetDC(window);
                if (source == IntPtr.Zero) throw new InvalidOperationException("Could not open the editor DC.");
                try
                {
                    dc = CreateCompatibleDC(source);
                    if (dc == IntPtr.Zero) throw new InvalidOperationException("Could not open a memory DC.");
                    bitmap = CreateCompatibleBitmap(source, rect.Width, rect.Height);
                    if (bitmap == IntPtr.Zero) throw new InvalidOperationException("Could not allocate the client bitmap.");
                    previous = SelectObject(dc, bitmap);
                    if (previous == IntPtr.Zero || previous == new IntPtr(-1))
                        throw new InvalidOperationException("Could not select the client bitmap.");
                }
                catch { Dispose(); throw; }
                finally { ReleaseDC(window, source); }
            }

            public uint Read()
            {
                const uint clientOnly = 1, renderFullContent = 2;
                if (dc == IntPtr.Zero || Owner(window) != pid || !PrintWindow(window, dc, clientOnly | renderFullContent))
                    throw new InvalidOperationException("Could not read the owned editor's composed client.");
                return Pixel(dc, sample);
            }

            public HistoryObservation ClickUntil(Point control, uint expected, int deferReadMs)
            {
                // Buttons activate on release. Exclude the deliberate hold from the timing.
                long posted = ClickOwnedButton(pid, window, control);
                if (deferReadMs > 0) Thread.Sleep(deferReadMs);
                uint lastPixel = uint.MaxValue;
                int polls = 0;
                while (ClockNanoseconds() - posted < 2000000000L)
                {
                    lastPixel = Read();
                    polls++;
                    if (lastPixel == expected)
                        return new HistoryObservation { PostedNs = posted, ObservedNs = ClockNanoseconds() };
                    Thread.Sleep(1);
                }
                throw new InvalidOperationException(String.Format(
                    "History button at screen ({0},{1}), expected client ({2},{3}) COLORREF {4:X6}, last {5:X6} after {6} captures.",
                    control.X, control.Y, sample.X, sample.Y, expected, lastPixel, polls));
            }

            public void Dispose()
            {
                if (previous != IntPtr.Zero && previous != new IntPtr(-1)) SelectObject(dc, previous);
                if (dc != IntPtr.Zero) DeleteDC(dc);
                if (bitmap != IntPtr.Zero) DeleteObject(bitmap);
                dc = bitmap = previous = IntPtr.Zero;
            }
        }

        public static void ChooseExportDestination(int process, IntPtr dialog, string path)
        {
            var title = new StringBuilder(128);
            GetWindowText(dialog, title, title.Capacity);
            if (Owner(dialog) != process || title.ToString() != "Export image")
                throw new InvalidOperationException("Expected the test process's Export image dialog.");

            bool cancel = String.IsNullOrEmpty(path);
            if (!cancel)
            {
                IntPtr fileName = IntPtr.Zero;
                EnumChildWindows(dialog, delegate(IntPtr child, IntPtr context) {
                    if (GetDlgCtrlID(child) != 1001) return true;
                    var className = new StringBuilder(64);
                    GetClassName(child, className, className.Capacity);
                    if (className.ToString() != "Edit") return true;
                    fileName = child;
                    return false;
                }, IntPtr.Zero);
                const uint setText = 0x000C;
                if (fileName == IntPtr.Zero || SendMessage(fileName, setText, IntPtr.Zero, path) == IntPtr.Zero)
                    throw new InvalidOperationException("Could not fill the file name in the owned dialog.");
            }
            const uint command = 0x0111;
            if (!PostMessage(dialog, command, new UIntPtr(cancel ? 2u : 1u), IntPtr.Zero))
                throw new Win32Exception();
        }

        private static uint Pixel(IntPtr dc, Point point)
        {
            uint color = GetPixel(dc, point.X, point.Y);
            if (color == uint.MaxValue) throw new InvalidOperationException("A test pixel was outside the visible desktop.");
            return color;
        }

        private static IntPtr Desktop()
        {
            IntPtr dc = GetDC(IntPtr.Zero);
            if (dc == IntPtr.Zero) throw new Win32Exception();
            return dc;
        }

        public static uint ClientPixel(IntPtr hwnd, Point point)
        {
            point = Screen(hwnd, point);
            RequirePoint(hwnd, point);
            IntPtr dc = Desktop();
            try { return Pixel(dc, point); }
            finally { ReleaseDC(IntPtr.Zero, dc); }
        }

        public static bool IsBlack(uint color)
        {
            return (color & 255) < 12 && ((color >> 8) & 255) < 12 && ((color >> 16) & 255) < 12;
        }

        public static HoverResult Hover(IntPtr hwnd, Point point, Rect button, int dwell)
        {
            Point origin = Screen(hwnd, new Point(0, 0));
            point = new Point(origin.X + point.X, origin.Y + point.Y);
            RequirePoint(hwnd, point);
            IntPtr dc = Desktop();
            try
            {
                uint baseline = Pixel(dc, point);
                var clock = Stopwatch.StartNew();
                Move(point);
                double first = -1;
                uint color = baseline;
                while (clock.ElapsedMilliseconds < dwell)
                {
                    Point actual;
                    if (!GetCursorPos(out actual)) throw new Win32Exception();
                    if (GetForegroundWindow() != hwnd || actual.X < origin.X + button.Left ||
                        actual.X >= origin.X + button.Right || actual.Y < origin.Y + button.Top ||
                        actual.Y >= origin.Y + button.Bottom)
                        throw new InvalidOperationException("The pointer left the measured control or the test window lost focus.");
                    color = Pixel(dc, point);
                    if (first < 0 && color != baseline) first = clock.Elapsed.TotalMilliseconds;
                    Thread.Sleep(2);
                }
                return new HoverResult { Milliseconds = first, Before = baseline, Visible = color };
            }
            finally { ReleaseDC(IntPtr.Zero, dc); }
        }

        public static DragResult Drag(IntPtr hwnd, bool bottom, int delta, bool sampleEdge)
        {
            Rect outer;
            if (!GetWindowRect(hwnd, out outer)) throw new Win32Exception();
            Rect initial = Client(hwnd);
            int targetWidth = initial.Width + (bottom ? 0 : delta);
            int targetHeight = initial.Height + (bottom ? delta : 0);
            var start = bottom
                ? new Point((outer.Left + outer.Right) / 2, outer.Bottom - 5)
                : new Point(outer.Right - 5, (outer.Top + outer.Bottom) / 2);
            RequirePoint(hwnd, start);
            Move(start);
            var sizes = new HashSet<string>();
            var clock = Stopwatch.StartNew();
            double blackFrom = -1, longestBlack = 0;
            int samples = 0, blackSamples = 0;
            Point cursor = start;
            IntPtr dc = sampleEdge ? Desktop() : IntPtr.Zero;
            try
            {
                mouse_event(LeftDown, 0, 0, 0, UIntPtr.Zero);
                Thread.Sleep(80);
                for (int step = 1; step <= 12; step++)
                {
                    RequireCursor(hwnd, cursor);
                    int shift = delta * step / 12;
                    cursor = bottom ? new Point(start.X, start.Y + shift) : new Point(start.X + shift, start.Y);
                    Move(cursor);
                    Thread.Sleep(18);
                    Rect client = Client(hwnd);
                    if (step == 12)
                    {
                        // SetCursorPos queues the last native move. Releasing before Windows
                        // applies it can leave the window at the previous intermediate size.
                        long deadline = clock.ElapsedMilliseconds + 500;
                        while ((client.Width != targetWidth || client.Height != targetHeight) &&
                            clock.ElapsedMilliseconds < deadline)
                        {
                            RequireCursor(hwnd, cursor);
                            Thread.Sleep(4);
                            client = Client(hwnd);
                        }
                    }
                    sizes.Add(client.Width + "x" + client.Height);
                    if (!sampleEdge) continue;
                    var edge = bottom ? new Point(client.Width - 16, client.Height - 5)
                                      : new Point(client.Width - 5, client.Height - 16);
                    edge = Screen(hwnd, edge);
                    if (GetAncestor(WindowFromPoint(edge), Root) != hwnd) continue;
                    ++samples;
                    double now = clock.Elapsed.TotalMilliseconds;
                    if (IsBlack(Pixel(dc, edge)))
                    {
                        ++blackSamples;
                        if (blackFrom < 0) blackFrom = now;
                        longestBlack = Math.Max(longestBlack, now - blackFrom);
                    }
                    else
                    {
                        blackFrom = -1;
                    }
                }
                RequireCursor(hwnd, cursor);
            }
            finally
            {
                mouse_event(LeftUp, 0, 0, 0, UIntPtr.Zero);
                if (sampleEdge) ReleaseDC(IntPtr.Zero, dc);
            }
            Rect final = Client(hwnd);
            return new DragResult {
                Width = final.Width, Height = final.Height, DistinctSizes = sizes.Count,
                Samples = samples, BlackSamples = blackSamples, LongestBlackMs = longestBlack
            };
        }
    }
}
