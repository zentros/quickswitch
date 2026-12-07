/* A Windows program for the gamescope test (tests/gamescope.rs): QS Launcher starts it with Wine
   from a library entry, the way a Windows game runs on Linux (docs/LINUX.md section 5). It just
   opens a window and waits.
   Built in CI: x86_64-w64-mingw32-gcc -O2 -mwindows -o qs-wine-test.exe wine-test.c */
#include <windows.h>

static LRESULT CALLBACK proc(HWND w, UINT m, WPARAM a, LPARAM b) {
    if (m == WM_DESTROY) {
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcA(w, m, a, b);
}

int WINAPI WinMain(HINSTANCE h, HINSTANCE prev, LPSTR cmd, int show) {
    WNDCLASSA wc = {0};
    MSG msg;
    HWND w;
    (void)prev;
    (void)cmd;
    (void)show;
    wc.lpfnWndProc = proc;
    wc.hInstance = h;
    wc.lpszClassName = "QsWineTest";
    wc.hbrBackground = CreateSolidBrush(RGB(40, 120, 200));
    RegisterClassA(&wc);
    w = CreateWindowA("QsWineTest", "QS Wine Test", WS_OVERLAPPEDWINDOW, 0, 0, 800, 600, 0, 0, h, 0);
    ShowWindow(w, SW_SHOW);
    while (GetMessageA(&msg, 0, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageA(&msg);
    }
    return 0;
}
