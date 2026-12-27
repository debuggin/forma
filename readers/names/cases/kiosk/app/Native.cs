using System.Runtime.InteropServices;

namespace Kiosk;

internal static partial class Native
{
    private const string Library = "till";

    [DllImport(Library, EntryPoint = "till_total")]
    private static extern int Total(nint till);

    [LibraryImport(Library)]
    private static partial int till_reset(nint till);
}
