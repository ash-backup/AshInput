// Loaded by Windows PowerShell 5.1. Keep COM references explicit so the GC
// cannot change the timing of DllCanUnloadNow or leave an RCW after FreeLibrary.
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class PinyinTsfProbe
{
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);
    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    static extern IntPtr GetProcAddress(IntPtr module, string name);
    [DllImport("kernel32.dll")]
    static extern bool FreeLibrary(IntPtr module);

    delegate int ServerCall();
    delegate IntPtr Diagnostics(out int rollback);
    delegate int ClassObject(ref Guid clsid, ref Guid iid, out IntPtr result);
    delegate int Create(IntPtr self, IntPtr outer, ref Guid iid, out IntPtr result);
    delegate int Lock(IntPtr self, int locked);

    static T Export<T>(IntPtr dll, string name) where T : class
    {
        IntPtr address = GetProcAddress(dll, name);
        if (address == IntPtr.Zero)
            throw new Win32Exception(Marshal.GetLastWin32Error(), "GetProcAddress " + name);
        return (T)(object)Marshal.GetDelegateForFunctionPointer(address, typeof(T));
    }

    static T Method<T>(IntPtr obj, int slot) where T : class
    {
        IntPtr address = Marshal.ReadIntPtr(Marshal.ReadIntPtr(obj), IntPtr.Size * slot);
        return (T)(object)Marshal.GetDelegateForFunctionPointer(address, typeof(T));
    }

    static void Check(string stage, int actual, int expected)
    {
        if (actual != expected)
            throw new InvalidOperationException(String.Format(
                "{0} HRESULT=0x{1:X8}, expected 0x{2:X8}", stage, actual, expected));
    }

    static void Require(bool ok, string message)
    {
        if (!ok) throw new InvalidOperationException(message);
    }

    static void Release(ref IntPtr obj)
    {
        if (obj == IntPtr.Zero) return;
        Marshal.Release(obj);
        obj = IntPtr.Zero;
    }

    static void Smoke(ClassObject get, ServerCall unload, Guid clsid)
    {
        Guid factoryIid = new Guid("00000001-0000-0000-C000-000000000046");
        Guid tipIid = new Guid("AA80E7F7-2021-11D2-93E0-0060B067B86E");
        Guid unknownIid = new Guid("00000000-0000-0000-C000-000000000046");
        Guid exIid = new Guid("6E4E2102-F9CD-433D-B496-303CE03A6507");
        Guid none = Guid.Empty;
        IntPtr factory = IntPtr.Zero, tip = IntPtr.Zero, extended = IntPtr.Zero;
        IntPtr identity = IntPtr.Zero, other = IntPtr.Zero;
        try
        {
            Check("initial", unload(), 0);
            Check("wrong CLSID", get(ref none, ref factoryIid, out factory), unchecked((int)0x80040111));
            Require(factory == IntPtr.Zero, "wrong CLSID returned an object");
            Check("wrong factory IID", get(ref clsid, ref none, out factory), unchecked((int)0x80004002));
            Require(factory == IntPtr.Zero, "wrong factory IID returned an object");
            Check("failed requests released the factory", unload(), 0);
            Check("DllGetClassObject", get(ref clsid, ref factoryIid, out factory), 0);
            Require(factory != IntPtr.Zero, "null factory");
            Check("factory alive", unload(), 1);
            Check("lock", Method<Lock>(factory, 4)(factory, 1), 0);
            Release(ref factory);
            Check("server lock only", unload(), 1);
            Check("reacquire factory", get(ref clsid, ref factoryIid, out factory), 0);
            Check("unlock", Method<Lock>(factory, 4)(factory, 0), 0);
            Check("unbalanced unlock", Method<Lock>(factory, 4)(factory, 0), unchecked((int)0x8000FFFF));
            Check("factory survives unbalanced unlock", unload(), 1);

            Create create = Method<Create>(factory, 3);
            Check("aggregation", create(factory, factory, ref unknownIid, out tip), unchecked((int)0x80040110));
            Require(tip == IntPtr.Zero, "aggregation returned an object");
            Check("wrong processor IID", create(factory, IntPtr.Zero, ref none, out tip), unchecked((int)0x80004002));
            Require(tip == IntPtr.Zero, "wrong processor IID returned an object");
            Check("CreateInstance(ITfTextInputProcessor)", create(factory, IntPtr.Zero, ref tipIid, out tip), 0);
            Require(tip != IntPtr.Zero, "null processor");
            Release(ref factory);
            Check("processor only", unload(), 1);
            Check("QI IUnknown", Marshal.QueryInterface(tip, ref unknownIid, out identity), 0);
            Check("QI ITfTextInputProcessorEx", Marshal.QueryInterface(tip, ref exIid, out extended), 0);
            Check("QI extended identity", Marshal.QueryInterface(extended, ref unknownIid, out other), 0);
            Require(identity != IntPtr.Zero && other == identity, "inconsistent COM identity");
            Release(ref other);
            Release(ref identity);
            Release(ref tip);
            Check("extended interface only", unload(), 1);
        }
        finally
        {
            Release(ref other);
            Release(ref identity);
            Release(ref extended);
            Release(ref tip);
            Release(ref factory);
        }
        Check("all released", unload(), 0);
        Console.WriteLine("PASS exports=4 factory lock aggregation IID IUnknown ITfTextInputProcessor ITfTextInputProcessorEx unload=0/1/0");
    }

    public static void Run(string path, string action, Guid clsid)
    {
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        IntPtr dll = LoadLibraryExW(path, IntPtr.Zero, 0x900);
        if (dll == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error(), "LoadLibraryExW " + path);
        ServerCall unload = null;
        try
        {
            ClassObject get = Export<ClassObject>(dll, "DllGetClassObject");
            unload = Export<ServerCall>(dll, "DllCanUnloadNow");
            ServerCall register = Export<ServerCall>(dll, "DllRegisterServer");
            ServerCall unregister = Export<ServerCall>(dll, "DllUnregisterServer");
            if (action.Equals("Smoke", StringComparison.OrdinalIgnoreCase))
            {
                Smoke(get, unload, clsid);
                return;
            }
            bool install = action.Equals("Install", StringComparison.OrdinalIgnoreCase);
            Require(install || action.Equals("Uninstall", StringComparison.OrdinalIgnoreCase), "invalid action");
            Diagnostics stage = Export<Diagnostics>(dll, "PinyinTsfRegistrationStage");
            int hr = install ? register() : unregister();
            if (hr != 0)
            {
                int rollback;
                string name = Marshal.PtrToStringAnsi(stage(out rollback));
                throw new InvalidOperationException(String.Format(
                    "{0} stage={1} HRESULT=0x{2:X8} rollback=0x{3:X8}", action, name, hr, rollback));
            }
        }
        finally
        {
            if (unload == null || unload() == 0) FreeLibrary(dll);
        }
    }
}
