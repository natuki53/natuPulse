using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using System.Text.Json;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Graphics;
using Windows.System;

namespace NatuPulse.Settings;

public sealed partial class SettingsWindow : Window
{
    private Model _model;
    private JsonElement _labels;
    private string _language = "";
    private bool _applying;
    private bool _dialogOpen;
    private const int PreviewSide = 128;
    private const int FrameBytes = PreviewSide * PreviewSide * 4;
    private byte[] _frames = [];
    private WriteableBitmap? _bitmap;
    private int _renderedFrame = -1;
    private byte _frame = byte.MaxValue;
    private int? _previewLoad;
    private readonly (ToggleSwitch Control, string Key)[] _measurements;
    private readonly nint _hwnd;

    [LibraryImport("user32.dll")]
    private static partial uint GetDpiForWindow(nint hwnd);
    [LibraryImport("user32.dll")]
    private static partial int IsIconic(nint hwnd);
    [LibraryImport("dwmapi.dll")]
    private static partial int DwmSetWindowAttribute(nint hwnd, uint attribute, ref int value, uint size);

    internal SettingsWindow(Model model)
    {
        _model = model;
        InitializeComponent();
        _hwnd = WinRT.Interop.WindowNative.GetWindowHandle(this);
        var icon = Path.Combine(AppContext.BaseDirectory, "natupulse.ico");
        if (File.Exists(icon)) AppWindow.SetIcon(icon);
        Root.ActualThemeChanged += (_, _) => TitleTheme();
        Activated += (_, _) => Animate(_frame);
        Navigation.SelectedItem = GeneralTab;

        foreach (var (control, field) in new (ComboBox, string)[] {
            (Character, "character"), (Metric, "metric"), (PanelStyle, "panel"),
            (ThemeChoice, "theme"), (LanguageChoice, "language"), (Gpu, "gpu"), (Interval, "interval") })
        {
            control.SelectionChanged += (_, _) =>
            {
                if (!_applying && control.SelectedIndex >= 0)
                    App.Send($"set {field} {control.SelectedIndex}");
            };
        }
        // 本体の MetricKind::ALL と同じ順序で送受信する。
        _measurements = [
            (MeasureCpu, "cpu"), (MeasureGpu, "gpu"), (MeasureRam, "ram"),
            (MeasureVram, "vram"), (MeasureNetwork, "network"), (MeasureStorage, "storage")
        ];
        var switches = _measurements.Select((entry, i) => (entry.Control, $"measure{i}"));
        foreach (var (control, field) in switches.Append((Startup, "startup"))
                     .Append((PauseInVrchat, "vrchat")).Append((PauseInGame, "game")).Append((Updates, "updates")))
        {
            control.Toggled += (_, _) =>
            {
                if (!_applying) App.Send($"set {field} {(control.IsOn ? 1 : 0)}");
            };
        }
        AvatarSize.ValueChanged += (_, args) =>
        {
            var percent = (int)Math.Round(args.NewValue);
            SizeLabel.Text = $"{percent}%";
            if (!_applying) App.Send($"set size {percent}");
        };
        PreviewLoad.ValueChanged += (_, args) =>
        {
            if (!_applying) SimulateLoad((int)Math.Round(args.NewValue));
        };
        // 実測中に先頭の 0% を直接選んだ場合、ValueChanged は発生しない。
        PreviewLoad.AddHandler(UIElement.TappedEvent,
            new TappedEventHandler((_, _) => SimulateLoad((int)Math.Round(PreviewLoad.Value))), true);
        PreviewLoad.PreviewKeyDown += (_, args) =>
        {
            if (args.Key == VirtualKey.Home) SimulateLoad(0);
        };
        Apply(model);
        SizeToScreen();
    }

    private void SizeToScreen()
    {
        var work = DisplayArea.GetFromWindowId(AppWindow.Id, DisplayAreaFallback.Primary).WorkArea;
        var scale = Math.Max(1, GetDpiForWindow(_hwnd) / 96.0);
        var width = Math.Min((int)Math.Round(640 * scale), work.Width - 32);
        var height = Math.Min((int)Math.Round(632 * scale), work.Height - 32);
        AppWindow.MoveAndResize(new RectInt32(work.X + (work.Width - width) / 2,
            work.Y + (work.Height - height) / 2, width, height));
    }

    private void FooterSizeChanged(object sender, SizeChangedEventArgs args)
    {
        var grid = (Grid)sender;
        var available = args.NewSize.Width - grid.Padding.Left - grid.Padding.Right - grid.ColumnSpacing;
        Pause.Width = Dismiss.Width = Math.Clamp(available / 2, 0, (double)Root.Resources["FieldWidth"]);
    }

    private void PreviewSizeChanged(object sender, SizeChangedEventArgs args)
    {
        bool stack = args.NewSize.Width < 504;
        Grid.SetColumnSpan(PreviewAvatar, stack ? 2 : 1);
        Grid.SetColumn(PreviewControls, stack ? 0 : 1);
        Grid.SetColumnSpan(PreviewControls, stack ? 2 : 1);
        Grid.SetRow(PreviewControls, stack ? 1 : 0);
        PreviewControls.Margin = new Thickness(0, stack ? 12 : 0, 0, 0);
    }

    private void MeasurementsSizeChanged(object sender, SizeChangedEventArgs args)
    {
        int columns = args.NewSize.Width switch { >= 520 => 3, >= 350 => 2, _ => 1 };
        int span = ((Grid)sender).ColumnDefinitions.Count / columns;
        for (int i = 0; i < _measurements.Length; i++)
        {
            var control = _measurements[i].Control;
            Grid.SetRow(control, i / columns);
            Grid.SetColumn(control, i % columns * span);
            Grid.SetColumnSpan(control, span);
        }
    }

    private void TitleTheme()
    {
        int dark = Root.ActualTheme == ElementTheme.Dark ? 1 : 0;
        DwmSetWindowAttribute(_hwnd, 20, ref dark, sizeof(int)); // DWMWA_USE_IMMERSIVE_DARK_MODE
    }

    internal void BringForward()
    {
        if (IsIconic(_hwnd) != 0 && AppWindow.Presenter is OverlappedPresenter presenter)
            presenter.Restore();
        Activate();
    }

    private string T(string key) => _labels.GetProperty(key).GetString()!;
    private static Visibility When(bool show) => show ? Visibility.Visible : Visibility.Collapsed;

    private void Localize(string language)
    {
        _language = language;
        using var stream = typeof(SettingsWindow).Assembly.GetManifestResourceStream($"{language}.json")!;
        using var doc = JsonDocument.Parse(stream);
        _labels = doc.RootElement.Clone();
        Root.Language = language;
        Title = T("settings.title");
        CharacterTab.Content = T("settings.section.character");
        DisplayTab.Content = T("settings.section.appearance");
        GeneralTab.Content = T("settings.section.general");
        AboutTab.Content = T("settings.section.about");
        SupportTab.Content = T("settings.section.support");
        SupportTitle.Text = T("support.heading");
        SupportBody.Text = T("support.body");
        BoothRow.Header = T("support.booth");
        BoothRow.Description = T("support.desc.booth");
        SponsorsRow.Header = T("support.sponsors");
        SponsorsRow.Description = T("support.desc.sponsors");
        MeasurementsTitle.Text = T("settings.measurements");
        MeasurementsHint.Text = T("settings.desc.measurements");
        foreach (var (control, key) in _measurements)
        {
            control.OnContent = control.OffContent = T(key == "ram" ? "settings.memory" : $"metric.{key}");
            AutomationProperties.SetName(control, T($"settings.measure.{key}"));
        }
        Metric.PlaceholderText = T("popup.no_metrics");
        PreviewTitle.Text = T("settings.preview");
        PreviewHint.Text = T("settings.desc.preview");
        PreviewReset.Content = T("settings.preview_reset");
        AutomationProperties.SetName(PreviewAvatar, PreviewTitle.Text);
        AutomationProperties.SetName(PreviewLoad, T("settings.preview_load"));
        AutomationProperties.SetHelpText(PreviewLoad, PreviewHint.Text);
        UpdatePreviewState();
        SizeRow.Header = T("settings.size");
        AutomationProperties.SetName(AvatarSize, T("settings.size"));
        AutomationProperties.SetName(SizeReset, T("settings.size_reset"));
        ToolTipService.SetToolTip(SizeReset, T("settings.size_reset"));
        foreach (var (row, key) in new (CommunityToolkit.WinUI.Controls.SettingsCard, string)[] {
            (CharacterRow, "character"), (MetricRow, "metric"), (PositionRow, "placement"),
            (ThemeRow, "theme"), (LanguageRow, "language"), (PanelStyleRow, "panel_style"),
            (GpuRow, "gpu"), (StartupRow, "autostart"), (VrchatRow, "pause_vrchat"),
            (GameRow, "pause_in_game"), (UpdatesRow, "update"),
            (CheckRow, "check_label"), (IntervalRow, "interval") })
        {
            var label = T($"settings.{key}");
            row.Header = label;
            if (row.Content is ComboBox or ToggleSwitch)
                AutomationProperties.SetName((FrameworkElement)row.Content, label);
        }
        LicensesHeading.Text = T("settings.licenses");
        SetAboutRow(AboutRow, "\uE946", T("menu.about"), _model.About.Heading);
        SetAboutRow(AppLicenseRow, "\uE943", _model.AppLicense.Title, "MIT License  ·  © 2026 natuPulse contributors");
        SetAboutRow(AvatarLicensesRow, "\uE77B", _model.Avatars.Title, T("credits.avatars_desc"));
        SetAboutRow(ThirdPartyRow, "\uE8F1", _model.ThirdParty.Title, T("credits.third_party_desc"));
        PositionRow.Description = T("settings.desc.placement");
        PanelStyleRow.Description = T("settings.desc.panel_style");
        AutomationProperties.SetHelpText(PanelStyle, T("settings.desc.panel_style"));
        TaskbarLabel.Text = T("settings.open_taskbar");
        AutomationProperties.SetName(Taskbar, TaskbarLabel.Text);
        Dismiss.Content = T("settings.close");
        foreach (var control in new[] { Startup, PauseInVrchat, PauseInGame, Updates })
        {
            control.OnContent = T("common.on");
            control.OffContent = T("common.off");
        }
    }

    private static void SetAboutRow(Button row, string glyph, string title, string description)
    {
        row.Content = new AboutEntry(glyph, title, description);
        AutomationProperties.SetName(row, title);
        AutomationProperties.SetHelpText(row, description);
    }

    private void SetSupportButton(Button button, TextBlock label, FontIcon icon, string key, bool available)
    {
        button.IsEnabled = available;
        icon.Visibility = When(available);
        label.Text = T(available ? "common.open" : "support.unavailable");
        AutomationProperties.SetName(button, $"{T(key)} {label.Text}");
    }

    private void ChoiceTextTrimmed(TextBlock label, IsTextTrimmedChangedEventArgs args)
    {
        ToolTipService.SetToolTip(label, label.IsTextTrimmed ? label.Text : null);
    }

    // 同じ内容のリストを作り直すと展開中のポップアップやフォーカスが失われる。
    private static void Choose(ComboBox box, Choice value)
    {
        if (box.Items.Count != value.Items.Length ||
            !value.Items.Select((text, i) => Equals(box.Items[i], text)).All(same => same))
        {
            box.Items.Clear();
            foreach (string item in value.Items) box.Items.Add(item);
        }
        box.IsEnabled = value.Items.Length > 1;
        int index = value.Selected < value.Items.Length ? value.Selected : -1;
        if (box.SelectedIndex != index) box.SelectedIndex = index;
    }

    internal void Apply(Model model)
    {
        _applying = true;
        try
        {
            _model = model;
            if (_language != model.Language) Localize(model.Language);
            Root.RequestedTheme = model.Theme.Selected switch
            {
                1 => ElementTheme.Light,
                2 => ElementTheme.Dark,
                _ => ElementTheme.Default
            };
            TitleTheme();
            AvatarSize.Maximum = model.Size.Max;
            AvatarSize.Minimum = model.Size.Min;
            AvatarSize.StepFrequency = model.Size.Step;
            AvatarSize.SmallChange = model.Size.Step;
            AvatarSize.LargeChange = 10;
            AvatarSize.Value = model.Size.Percent;
            SizeLabel.Text = $"{model.Size.Percent}%";
            Choose(Character, model.Character);
            Choose(Metric, model.Metric);
            MetricRow.Description = model.Metric.Items.Length == 0 ? T("settings.desc.no_metrics") : string.Empty;
            model.Theme.Items[0] = T("theme.windows");
            Choose(ThemeChoice, model.Theme);
            Choose(LanguageChoice, model.Locale);
            Choose(Interval, model.Interval);
            for (int i = 0; i < _measurements.Length; i++)
                _measurements[i].Control.IsOn = model.Measurements[i];
            Choose(Gpu, model.Gpu);
            Gpu.IsEnabled &= MeasureGpu.IsOn || MeasureVram.IsOn;
            Choose(PanelStyle, model.PanelStyle);
            Startup.IsOn = model.Autostart;
            PauseInVrchat.IsOn = model.PauseInVrchat;
            PauseInGame.IsOn = model.PauseInGame;
            UpdatesRow.Visibility = CheckRow.Visibility = When(model.UpdateCheck.HasValue);
            Updates.IsOn = model.UpdateCheck ?? false;
            Check.IsEnabled = !model.UpdateBusy;
            Check.Content = T(model.UpdateBusy ? "settings.checking" : "settings.check_now");
            SetSupportButton(Booth, BoothLabel, BoothExternal, "support.booth", model.BoothAvailable);
            SetSupportButton(Sponsors, SponsorsLabel, SponsorsExternal, "support.sponsors", model.SponsorsAvailable);
            Pause.IsEnabled = !model.VrchatActive && !model.GameActive;
            PauseIcon.Glyph = model.Paused && Pause.IsEnabled ? "\uE768" : "\uE769";
            PauseLabel.Text = T(model switch
            {
                { VrchatActive: true } => "menu.vrchat_paused",
                { GameActive: true } => "menu.game_paused",
                { Paused: true } => "menu.resume",
                _ => "menu.pause",
            });
            AutomationProperties.SetName(Pause, PauseLabel.Text);
        }
        finally { _applying = false; }
    }

    internal void LoadFrames(byte[] bytes)
    {
        // Rust 側がトレイと同じ切り出し・配色で作った乗算済み BGRA。最後の 1 枚は待機時用（最大 24枚 × 7段階 + 待機）。
        if (bytes.Length % FrameBytes != 0 || bytes.Length > 169 * FrameBytes) return;
        _frames = bytes;
        _renderedFrame = -1;
        Animate(_frame);
    }

    internal void Animate(byte frame)
    {
        _frame = frame;
        if (CharacterPage.Visibility != Visibility.Visible || IsIconic(_hwnd) != 0) return;
        // 選択中の 1 コマだけを転送する。タブが隠れている間は画像を作成しない。
        if (_frames.Length == 0)
        {
            PreviewAvatar.Source = null;
            return;
        }
        int index = Math.Min((int)frame, _frames.Length / FrameBytes - 1);
        if (_renderedFrame == index) return;
        _bitmap ??= new WriteableBitmap(PreviewSide, PreviewSide);
        using (var buffer = _bitmap.PixelBuffer.AsStream())
            buffer.Write(_frames, index * FrameBytes, FrameBytes);
        _bitmap.Invalidate();
        if (PreviewAvatar.Source is null) PreviewAvatar.Source = _bitmap;
        _renderedFrame = index;
    }

    private void UpdatePreviewState()
    {
        PreviewValue.Text = _previewLoad is int percent
            ? $"{T("settings.preview_load")} {percent}%"
            : T("settings.preview_live");
        PreviewReset.IsEnabled = _previewLoad.HasValue;
    }

    private void SimulateLoad(int percent)
    {
        if (_previewLoad == percent) return;
        _previewLoad = percent;
        UpdatePreviewState();
        App.Send($"preview {percent}");
    }

    private void ResumeLivePreview()
    {
        if (!_previewLoad.HasValue) return;
        _previewLoad = null;
        _applying = true;
        try { PreviewLoad.Value = 0; }
        finally { _applying = false; }
        UpdatePreviewState();
        App.Send("preview live");
    }

    private void ResetPreview(object sender, RoutedEventArgs args)
    {
        if (PreviewReset.FocusState == FocusState.Keyboard)
            PreviewLoad.Focus(FocusState.Keyboard);
        ResumeLivePreview();
    }

    private void Navigate(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        if (args.SelectedItem is not NavigationViewItem selected) return;
        if (selected != CharacterTab) ResumeLivePreview();
        CharacterPage.Visibility = When(selected == CharacterTab);
        DisplayPage.Visibility = When(selected == DisplayTab);
        GeneralPage.Visibility = When(selected == GeneralTab);
        AboutPage.Visibility = When(selected == AboutTab);
        SupportPage.Visibility = When(selected == SupportTab);
        PageScroll.ChangeView(null, 0, null, true);
        Animate(_frame);
    }

    private void RootKeyDown(object sender, KeyRoutedEventArgs args)
    {
        if (args.Key != VirtualKey.Escape || _dialogOpen || args.Handled) return;
        if (new[] { Character, Metric, ThemeChoice, LanguageChoice, Gpu, Interval, PanelStyle }.Any(c => c.IsDropDownOpen)) return;
        args.Handled = true;
        Close();
    }

    private void ResetSize(object sender, RoutedEventArgs e) => AvatarSize.Value = _model.Size.Default;
    private void DismissClick(object sender, RoutedEventArgs e) => Close();
    private void OpenTaskbar(object sender, RoutedEventArgs e) => App.Send("taskbar");
    private void OpenBooth(object sender, RoutedEventArgs e) => App.Send("booth");
    private void OpenSponsors(object sender, RoutedEventArgs e) => App.Send("sponsors");
    private void CheckUpdates(object sender, RoutedEventArgs e) => App.Send("check");
    private void TogglePause(object sender, RoutedEventArgs e) => App.Send("pause");

    private ItemsControl Entries(string template, object items) => new()
    {
        ItemTemplate = (DataTemplate)Root.Resources[template],
        ItemsSource = items,
    };

    private async void ShowAbout(object sender, RoutedEventArgs e)
    {
        var about = _model.About;
        await ShowInfo(about.Heading, about.Content, Entries("ExternalLink", about.Links));
    }

    private async void ShowLicense(object sender, RoutedEventArgs e)
    {
        var row = (Button)sender;
        var page = row == AppLicenseRow ? _model.AppLicense
            : row == AvatarLicensesRow ? _model.Avatars : _model.ThirdParty;
        await ShowInfo(page.Title, page.Intro, Entries("LicenseSection", page.Sections), row == ThirdPartyRow);
    }

    private async Task ShowInfo(string title, string intro, ItemsControl entries, bool notices = false)
    {
        if (_dialogOpen) return;
        _dialogOpen = true;
        // ダイアログの見出しと操作ボタンを残し、長い本文だけスクロールする。
        var scroll = new ScrollViewer
        {
            HorizontalScrollMode = ScrollMode.Disabled,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            Margin = new Thickness(0, 0, -12, 0),
            IsTabStop = true,
        };
        void FitBody(object? sender, SizeChangedEventArgs? args) =>
            scroll.MaxHeight = Math.Clamp(Root.ActualHeight - 200, 80, 600);
        FitBody(null, null);
        Root.SizeChanged += FitBody;
        try
        {
            var stack = new StackPanel { Spacing = 14, Margin = new Thickness(0, 0, 12, 0) };
            if (!string.IsNullOrEmpty(intro))
            {
                stack.Children.Add(new TextBlock
                {
                    Text = intro,
                    IsTextSelectionEnabled = true,
                    TextWrapping = TextWrapping.Wrap
                });
            }
            stack.Children.Add(entries);
            scroll.Content = stack;
            var dialog = new ContentDialog
            {
                XamlRoot = Root.XamlRoot,
                RequestedTheme = Root.RequestedTheme,
                Title = title,
                Content = scroll,
                CloseButtonText = T("settings.close"),
                PrimaryButtonText = notices ? T("credits.open_notices") : "",
                DefaultButton = ContentDialogButton.Close,
            };
            if (await dialog.ShowAsync() == ContentDialogResult.Primary && notices)
                App.Send("notices");
        }
        finally
        {
            Root.SizeChanged -= FitBody;
            _dialogOpen = false;
        }
    }
}
