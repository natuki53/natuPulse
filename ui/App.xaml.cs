using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.UI.Xaml;

namespace NatuPulse.Settings;

// 設定と計測を所有するのは本体だけ。設定画面は継承した標準入出力でやり取りする。
internal sealed record Sizing(int Percent, int Default, int Min, int Max, int Step);
internal sealed record Choice(string[] Items, int Selected);
public sealed record AboutEntry(string Glyph, string Title, string Description);
public sealed record Link(string Label, string Url)
{
    public Uri? Destination => Uri.TryCreate(Url, UriKind.Absolute, out var uri) && uri.Scheme == "https"
        ? uri : null;
}
public sealed record Info(string Heading, string Content, Link[] Links, string? Detail = null, int? PackIndex = null)
{
    public bool HasPackLicense => PackIndex.HasValue;
    public string PackLabel => $"{Heading} LICENSE.md";
    public void OpenPackLicense()
    {
        if (PackIndex is int index) App.Send($"pack-license {index}");
    }

    public bool HasDetail => !string.IsNullOrWhiteSpace(Detail);
    public bool HasContent => !string.IsNullOrWhiteSpace(Content);
    public bool HasLinks => Links.Length != 0;
}
internal sealed record LicensePage(string Title, string Intro, Info[] Sections);
internal sealed record Model(
    string Language, Sizing Size, Choice Character, Choice Metric, Choice Theme,
    Choice Locale, Choice Gpu, Choice Interval, bool[] Measurements,
    Choice PanelStyle, bool Autostart, bool PauseInVrchat, bool PauseInGame,
    bool? UpdateCheck, bool UpdateBusy, bool Paused, bool VrchatActive, bool GameActive,
    bool BoothAvailable, bool SponsorsAvailable, Info About,
    LicensePage AppLicense, LicensePage Avatars, LicensePage ThirdParty);

[JsonSerializable(typeof(Model))]
internal partial class SettingsJson : JsonSerializerContext { }

public partial class App : Application
{
    private SettingsWindow? _window;
    private bool _closing;
    private static readonly StreamWriter Output = new(Console.OpenStandardOutput(), new UTF8Encoding(false))
    {
        AutoFlush = true,
    };

    public App() => InitializeComponent();

    internal static void Send(string command)
    {
        try { Output.WriteLine(command); }
        catch (IOException) { Current.Exit(); }
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        if (!Environment.GetCommandLineArgs().Contains("--hosted"))
        {
            Exit();
            return;
        }
        var dispatcher = Microsoft.UI.Dispatching.DispatcherQueue.GetForCurrentThread();
        _ = Task.Run(() =>
        {
            try
            {
                using var input = new BinaryReader(Console.OpenStandardInput());
                while (true)
                {
                    var kind = input.ReadByte();
                    var size = input.ReadInt32();
                    // 最大 24 コマ × 7 段階と待機 1 枚、128 px の BGRA。
                    if (size < 0 || size > (kind == 2 ? 169 * 128 * 128 * 4 : 4 * 1024 * 1024)) break;
                    var data = input.ReadBytes(size);
                    if (data.Length != size || !dispatcher.TryEnqueue(() => Receive(kind, data))) break;
                }
            }
            catch (IOException) { }
            finally { dispatcher.TryEnqueue(() => Exit()); }
        });
    }

    private void Receive(byte kind, byte[] data)
    {
        // 閉じる直前に DispatcherQueue に入った描画通知で破棄済みの XAML に触れない。
        if (_closing) return;
        try
        {
            switch (kind)
            {
                case 1:
                    var model = JsonSerializer.Deserialize(data, SettingsJson.Default.Model);
                    if (model is null) { Exit(); return; }
                    if (_window is null)
                    {
                        _window = new SettingsWindow(model);
                        _window.Closed += (_, _) =>
                        {
                            _closing = true;
                            Send("closed");
                            Exit();
                        };
                        _window.Activate();
                        Send($"ready {WinRT.Interop.WindowNative.GetWindowHandle(_window)}");
                    }
                    else { _window.Apply(model); }
                    break;
                case 2: _window?.LoadFrames(data); break;
                case 3 when data.Length == 1: _window?.Animate(data[0]); break;
                case 4: _window?.BringForward(); break;
            }
        }
        catch (Exception error)
        {
            Send($"error {error.HResult:X8} {error.Message.ReplaceLineEndings(" ")}");
            Exit();
        }
    }
}
