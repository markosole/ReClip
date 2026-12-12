using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

namespace RuneShot.Verification
{
    public static partial class Native
    {
        [StructLayout(LayoutKind.Sequential)]
        private struct CursorInfo { public int size, flags; public IntPtr handle; public Point position; }
        [StructLayout(LayoutKind.Sequential)]
        private struct IconInfo { public int icon, hotX, hotY; public IntPtr mask, color; }
        [StructLayout(LayoutKind.Sequential)]
        private struct BitmapInfo
        {
            public int size, width, height; public short planes, bits;
            public int compression, bytes, xResolution, yResolution, colors, important;
        }
        [StructLayout(LayoutKind.Sequential)]
        private struct NativeBitmap
        {
            public int type, width, height, stride; public ushort planes, bits; public IntPtr data;
        }
        [DllImport("user32.dll")] private static extern bool GetCursorInfo(ref CursorInfo info);
        [DllImport("user32.dll")] private static extern bool GetIconInfo(IntPtr handle, out IconInfo info);
        [DllImport("gdi32.dll", EntryPoint = "GetObjectW")] private static extern int GetBitmapObject(IntPtr handle, int size, out NativeBitmap bitmap);
        [DllImport("gdi32.dll")] private static extern int GetDIBits(IntPtr dc, IntPtr bitmap, uint first, uint count, byte[] bits, ref BitmapInfo info, uint usage);
        [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int key);
        [DllImport("user32.dll")] private static extern bool GetKeyboardState(byte[] keys);
        [DllImport("user32.dll")] private static extern bool SetKeyboardState(byte[] keys);

        public sealed class CursorBitmapSample
        {
            public int Width, Height, HotspotX, HotspotY, RedPixels, WhitePixels, CenterAlpha;
        }

        // Never focus a window or send system-wide keyboard input. Only the fixture's input
        // queue receives the temporary modifier and its matching key notifications.
        public sealed class OwnedCursorProbe : IDisposable
        {
            private readonly int pid;
            private readonly IntPtr window;
            private readonly Point original, sample;
            private readonly uint inputThread, testThread;
            private byte[] priorKeys;
            private bool attached;

            private OwnedCursorProbe(int pid, IntPtr window, Point original, Point sample)
            {
                this.pid = pid; this.window = window; this.original = original; this.sample = sample;
                testThread = GetCurrentThreadId();
                uint owner;
                inputThread = GetWindowThreadProcessId(window, out owner);
            }

            public static OwnedCursorProbe TryStart(int pid, IntPtr window, Point sample, out string unavailable)
            {
                Point original;
                unavailable = "The fixture HWND must be the foreground window.";
                if (Owner(window) != pid || GetForegroundWindow() != window) return null;
                unavailable = "The existing physical pointer must already be over the test editor.";
                if (!GetCursorPos(out original) || GetAncestor(WindowFromPoint(original), Root) != window) return null;
                unavailable = "The fixture's canvas sample point is covered.";
                if (GetAncestor(WindowFromPoint(sample), Root) != window) return null;
                unavailable = "A key or mouse button is physically pressed.";
                for (int key = 1; key < 256; key++)
                    if ((GetAsyncKeyState(key) & 0x8000) != 0) return null;
                var probe = new OwnedCursorProbe(pid, window, original, sample);
                if (!SetCursorPos(sample.X, sample.Y)) throw new Win32Exception();
                unavailable = null;
                return probe;
            }

            private void CheckOwner()
            {
                Point current;
                if (Owner(window) != pid || GetForegroundWindow() != window || !GetCursorPos(out current) ||
                    current.X != sample.X || current.Y != sample.Y || GetAncestor(WindowFromPoint(sample), Root) != window)
                    throw new InvalidOperationException("The guarded editor lost the foreground or physical pointer.");
            }

            public void HoldControl()
            {
                CheckOwner();
                for (int key = 1; key < 256; key++)
                    if ((GetAsyncKeyState(key) & 0x8000) != 0)
                        throw new InvalidOperationException("Physical input is active in the fixture.");
                if (!AttachThreadInput(testThread, inputThread, true))
                    throw new InvalidOperationException("Cannot access the owned editor's input queue.");
                attached = true;
                var saved = new byte[256];
                if (!GetKeyboardState(saved)) throw new Win32Exception();
                priorKeys = saved;
                var held = (byte[])saved.Clone();
                held[0x11] |= 0x80;
                held[0xA2] |= 0x80;
                if (!SetKeyboardState(held) || !PostMessage(window, 0x0100, new UIntPtr(0x11), new IntPtr(0x001D0001)))
                    throw new InvalidOperationException("Could not set Ctrl in the owned editor queue.");
            }

            public void RefreshHover()
            {
                CheckOwner();
                var p = sample;
                if (!ScreenToClient(window, ref p) ||
                    !PostMessage(window, 0x0200, UIntPtr.Zero, new IntPtr((p.Y << 16) | (p.X & 0xffff))))
                    throw new Win32Exception();
            }

            public void ReleaseControl()
            {
                if (!attached) return;
                try
                {
                    if (priorKeys != null) SetKeyboardState(priorKeys);
                    if (Owner(window) == pid)
                        PostMessage(window, 0x0101, new UIntPtr(0x11), new IntPtr(unchecked((int)0xC01D0001)));
                }
                finally
                {
                    AttachThreadInput(testThread, inputThread, false);
                    attached = false;
                    priorKeys = null;
                }
            }

            public CursorBitmapSample Read()
            {
                CheckOwner();
                var cursor = new CursorInfo { size = Marshal.SizeOf(typeof(CursorInfo)) };
                if (!GetCursorInfo(ref cursor) || (cursor.flags & 1) == 0 || cursor.handle == IntPtr.Zero)
                    throw new InvalidOperationException("The physical pointer has no visible native cursor.");
                IconInfo icon;
                if (!GetIconInfo(cursor.handle, out icon)) throw new Win32Exception();
                IntPtr dc = IntPtr.Zero;
                try
                {
                    NativeBitmap bitmap;
                    if (icon.color == IntPtr.Zero || GetBitmapObject(icon.color, Marshal.SizeOf(typeof(NativeBitmap)), out bitmap) == 0)
                        throw new InvalidOperationException("Expected a full-color native cursor.");
                    int width = bitmap.width, height = bitmap.height;
                    if (width < 1 || width > 256 || height < 1 || height > 256)
                        throw new InvalidOperationException("Unexpected native cursor bitmap extent.");
                    var info = new BitmapInfo { size = Marshal.SizeOf(typeof(BitmapInfo)), width = width,
                        height = -height, planes = 1, bits = 32 };
                    var pixels = new byte[width * height * 4];
                    dc = CreateCompatibleDC(IntPtr.Zero);
                    if (dc == IntPtr.Zero || GetDIBits(dc, icon.color, 0, (uint)height, pixels, ref info, 0) != height)
                        throw new InvalidOperationException("Failed to inspect the native cursor pixels.");
                    var result = new CursorBitmapSample { Width = width, Height = height,
                        HotspotX = icon.hotX, HotspotY = icon.hotY, CenterAlpha = pixels[4 * ((height / 2) * width + width / 2) + 3] };
                    for (int i = 0; i < pixels.Length; i += 4)
                    {
                        int b = pixels[i], g = pixels[i + 1], r = pixels[i + 2], a = pixels[i + 3];
                        if (a >= 80 && r >= 95 && r > 2 * g && r > 2 * b) result.RedPixels++;
                        if (a >= 80 && r >= 120 && Math.Abs(r - g) < 10 && Math.Abs(r - b) < 10) result.WhitePixels++;
                    }
                    return result;
                }
                finally
                {
                    if (dc != IntPtr.Zero) DeleteDC(dc);
                    if (icon.mask != IntPtr.Zero) DeleteObject(icon.mask);
                    if (icon.color != IntPtr.Zero) DeleteObject(icon.color);
                }
            }

            public uint ScreenPixel()
            {
                CheckOwner();
                IntPtr dc = Desktop();
                try { return Pixel(dc, sample); }
                finally { ReleaseDC(IntPtr.Zero, dc); }
            }

            public void Dispose()
            {
                ReleaseControl();
                Point current;
                if (Owner(window) == pid && GetForegroundWindow() == window && GetCursorPos(out current) &&
                    current.X == sample.X && current.Y == sample.Y && GetAncestor(WindowFromPoint(original), Root) == window)
                    SetCursorPos(original.X, original.Y);
            }
        }
    }
}
