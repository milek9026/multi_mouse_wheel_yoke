
using HIDMaestro;
using System.Globalization;
using System.Runtime.Versioning;

[assembly: SupportedOSPlatform("windows10.0.26100.0")]

using var ctx = new HMContext();

ctx.LoadDefaultProfiles();
ctx.InstallDriver();

var profile = ctx.GetProfile("xbox-360-wired")
    ?? throw new Exception("Brak profilu Xbox 360.");

using var ctrl = ctx.CreateController(profile);

Console.WriteLine("READY");

string? line;

while ((line = Console.ReadLine()) != null)
{
    if (line == "quit")
        break;

    string[] p = line.Split(',');

    if (p.Length != 6)
        continue;

    if (!float.TryParse(p[0], CultureInfo.InvariantCulture, out float lx) ||
        !float.TryParse(p[1], CultureInfo.InvariantCulture, out float ly) ||
        !float.TryParse(p[2], CultureInfo.InvariantCulture, out float rx) ||
        !float.TryParse(p[3], CultureInfo.InvariantCulture, out float ry) ||
        !float.TryParse(p[4], CultureInfo.InvariantCulture, out float lt) ||
        !float.TryParse(p[5], CultureInfo.InvariantCulture, out float rt))
        continue;

    var state = new HMGamepadState
    {
        Axes = HMGamepadStateHelpers.StandardAxes(
            profile,
            leftStickX: Math.Clamp(lx, 0f, 1f),
            leftStickY: Math.Clamp(ly, 0f, 1f),
            rightStickX: Math.Clamp(rx, 0f, 1f),
            rightStickY: Math.Clamp(ry, 0f, 1f),
            leftTrigger: Math.Clamp(lt, 0f, 1f),
            rightTrigger: Math.Clamp(rt, 0f, 1f)
        )
    };

    ctrl.SubmitState(in state);
}
