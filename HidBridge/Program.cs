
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

HMGamepadState Build(float lx, float ly, float rx, float ry, float lt, float rt, uint mask)
{
    var st = new HMGamepadState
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

    HMButton buttons = HMButton.None;
    if ((mask & (1u << 0)) != 0) buttons |= HMButton.A;
    if ((mask & (1u << 1)) != 0) buttons |= HMButton.B;
    if ((mask & (1u << 2)) != 0) buttons |= HMButton.X;
    if ((mask & (1u << 3)) != 0) buttons |= HMButton.Y;
    if ((mask & (1u << 4)) != 0) buttons |= HMButton.LeftBumper;
    if ((mask & (1u << 5)) != 0) buttons |= HMButton.RightBumper;
    if ((mask & (1u << 6)) != 0) buttons |= HMButton.Back;
    if ((mask & (1u << 7)) != 0) buttons |= HMButton.Start;
    if ((mask & (1u << 8)) != 0) buttons |= HMButton.LeftStick;
    if ((mask & (1u << 9)) != 0) buttons |= HMButton.RightStick;
    if ((mask & (1u << 10)) != 0) buttons |= HMButton.Guide;
    st.Buttons = buttons;

    bool up = (mask & (1u << 16)) != 0;
    bool down = (mask & (1u << 17)) != 0;
    bool left = (mask & (1u << 18)) != 0;
    bool right = (mask & (1u << 19)) != 0;

    HMHat hat = HMHat.None;
    if (up && right) hat = HMHat.NorthEast;
    else if (down && right) hat = HMHat.SouthEast;
    else if (down && left) hat = HMHat.SouthWest;
    else if (up && left) hat = HMHat.NorthWest;
    else if (up) hat = HMHat.North;
    else if (down) hat = HMHat.South;
    else if (left) hat = HMHat.West;
    else if (right) hat = HMHat.East;
    st.Hat = hat;

    return st;
}

var neutral = Build(0.5f, 0.5f, 0.5f, 0.5f, 0f, 0f, 0u);
ctrl.SubmitState(in neutral);

Console.WriteLine("READY");

string? line;

while ((line = Console.ReadLine()) != null)
{
    if (line == "quit")
        break;

    string[] p = line.Split(',');

    if (p.Length != 6 && p.Length != 7)
        continue;

    if (!float.TryParse(p[0], CultureInfo.InvariantCulture, out float lx) ||
        !float.TryParse(p[1], CultureInfo.InvariantCulture, out float ly) ||
        !float.TryParse(p[2], CultureInfo.InvariantCulture, out float rx) ||
        !float.TryParse(p[3], CultureInfo.InvariantCulture, out float ry) ||
        !float.TryParse(p[4], CultureInfo.InvariantCulture, out float lt) ||
        !float.TryParse(p[5], CultureInfo.InvariantCulture, out float rt))
        continue;

    uint mask = 0;
    if (p.Length == 7)
        uint.TryParse(p[6].Trim(), out mask);

    var state = Build(lx, ly, rx, ry, lt, rt, mask);
    ctrl.SubmitState(in state);
}
