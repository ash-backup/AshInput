# Run in a fresh STA process of the same architecture as the registered TIP.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Dll)

$ErrorActionPreference = 'Stop'
$path = (Get-Item -LiteralPath $Dll).FullName
Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class ActiveProfileProbe
{
    [StructLayout(LayoutKind.Sequential)]
    struct Profile
    {
        public uint Type;
        public ushort Language;
        public Guid ClassId, ProfileId, Category;
        public IntPtr Substitute;
        public uint Capabilities;
        public IntPtr Layout;
        public uint Flags;
    }

    [ComImport, Guid("AA80E801-2021-11D2-93E0-0060B067B86E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface ITfThreadMgr
    {
        void Activate(out uint client);
        void Deactivate();
    }

    [ComImport, Guid("71C6E74C-0F28-11D8-A82A-00065B84435C"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface ITfInputProcessorProfileMgr
    {
        void ActivateProfile(uint type, ushort lang, ref Guid id, ref Guid profile, IntPtr layout, uint flags);
        // Unused slots before GetActiveProfile.
        void DeactivateProfile();
        void GetProfile();
        void EnumProfiles();
        void ReleaseInputProcessor();
        void RegisterProfile();
        void UnregisterProfile();
        void GetActiveProfile(ref Guid category, out Profile profile);
    }

    public static void Check(string expected)
    {
        var thread = (ITfThreadMgr)Activator.CreateInstance(Type.GetTypeFromCLSID(
            new Guid("529A9E6B-6587-4F23-AB9E-9C7D683E3C50")));
        var manager = (ITfInputProcessorProfileMgr)Activator.CreateInstance(Type.GetTypeFromCLSID(
            new Guid("33C53A50-F456-4884-B049-85FD643ECFED")));
        var id = new Guid("F5DFA1B0-B81B-4262-A889-376B19C90620");
        var profile = new Guid("2ECC7D02-69C3-4137-BD1C-86CC66BC2317");
        var keyboard = new Guid("34745C63-B2F0-4784-8B67-5E12C8701A31");
        const uint ForProcess = 0x10000000, IgnoreCurrentLanguage = 4;
        uint client;
        thread.Activate(out client);
        try
        {
            // Do not enable a disabled profile or change the session's default.
            manager.ActivateProfile(1, 0x0804, ref id, ref profile, IntPtr.Zero, ForProcess | IgnoreCurrentLanguage);
            var timer = Stopwatch.StartNew();
            do
            {
                System.Windows.Forms.Application.DoEvents();
                Profile active;
                manager.GetActiveProfile(ref keyboard, out active);
                if (active.Language == 0x0804 && active.ClassId == id && active.ProfileId == profile)
                {
                    using (var process = Process.GetCurrentProcess())
                        foreach (ProcessModule module in process.Modules)
                            if (String.Equals(module.FileName, expected, StringComparison.OrdinalIgnoreCase))
                                return;
                }
                System.Threading.Thread.Sleep(20);
            } while (timer.ElapsedMilliseconds < 2500);
            throw new InvalidOperationException("Windows did not activate the registered TIP at " + expected);
        }
        finally
        {
            thread.Deactivate();
        }
    }
}
'@
[ActiveProfileProbe]::Check($path)
Write-Output "PASS process-only TSF activation zh-CN $path"
