using System;
using System.Globalization;
using System.IO;
using System.Speech.Recognition;
using System.Text;
using System.Threading;

internal static class WindowsDictation {
    private static int Main(string[] args) {
        Console.OutputEncoding = new UTF8Encoding(false);
        try {
            var culture = new CultureInfo(args.Length == 0 ? "en-US" : args[0]);
            var probe = args.Length > 1 && args[1] == "--probe";
            using (var audio = new MemoryStream()) {
                if (!probe) using (var input = Console.OpenStandardInput()) {
                    var buffer = new byte[8192];
                    int count;
                    while ((count = input.Read(buffer, 0, buffer.Length)) > 0) {
                        if (audio.Length + count > 8000000) return 2;
                        audio.Write(buffer, 0, count);
                    }
                }
                audio.Position = 0;
                using (var engine = new SpeechRecognitionEngine(culture)) {
                    engine.LoadGrammar(new DictationGrammar());
                    if (probe) return 0;
                    engine.SetInputToWaveStream(audio);
                    var text = new StringBuilder();
                    bool failed = false;
                    bool lowConfidence = false;
                    bool rejected = false;
                    using (var finished = new ManualResetEvent(false)) {
                        engine.SpeechRecognized += delegate(object sender, SpeechRecognizedEventArgs e) {
                            if (e.Result == null || string.IsNullOrWhiteSpace(e.Result.Text)) return;
                            if (e.Result.Confidence < 0.35f) {
                                lowConfidence = true;
                                return;
                            }
                            lock (text) {
                                if (text.Length > 0) text.Append(' ');
                                text.Append(e.Result.Text);
                            }
                        };
                        engine.SpeechRecognitionRejected += delegate {
                            rejected = true;
                        };
                        engine.RecognizeCompleted += delegate(object sender, RecognizeCompletedEventArgs e) {
                            failed = e.Error != null || e.Cancelled;
                            finished.Set();
                        };
                        engine.RecognizeAsync(RecognizeMode.Multiple);
                        if (!finished.WaitOne(TimeSpan.FromSeconds(25))) {
                            engine.RecognizeAsyncCancel();
                            return 3;
                        }
                        if (failed) return 2;
                    }
                    if (text.Length == 0) {
                        Console.Error.WriteLine(lowConfidence ? "low_confidence" : rejected ? "speech_rejected" : "no_match");
                    }
                    Console.WriteLine(text.ToString().Trim());
                }
            }
            return 0;
        } catch (Exception) {
            // Never echo audio, transcript or machine paths in failures.
            Console.Error.WriteLine("Windows offline dictation unavailable.");
            return 2;
        }
    }
}
