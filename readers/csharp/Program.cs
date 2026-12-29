// Tells from Roslyn's own trees who calls whom. One project is one unit; its lines are told in readers/FORMAT.md.
//
//   forma-csharp commands <tree> <folder> [words for msbuild]
//     asks MSBuild for the compiler's words for every project of a tree that was built, and keeps them in the folder as
//     compile_commands.json.
//   forma-csharp --root <tree> --built <tree that was built> --commands <folder> --units <file with a project in each line>
//                --out <file> [--others <folder>]...
//     others: folders in the tree with code that is not its own.
//   forma-csharp calls <assembly>
//     what the compiler has made: who calls whom by the instructions of an assembly, to hold the facts against.
using System.Collections.Concurrent;
using System.Collections.Immutable;
using System.Diagnostics;
using System.Globalization;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Xml.Linq;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Microsoft.CodeAnalysis.Diagnostics;
using Microsoft.CodeAnalysis.Operations;
using Microsoft.CodeAnalysis.Text;

try
{
    switch (args)
    {
        case ["commands", var root, var folder, .. var more]: return Commands.Keep(Path.GetFullPath(root), Path.GetFullPath(folder), more);
        case ["calls", var assembly]: Made.Tell(assembly); return 0;
        default: return Read(args);
    }
}
catch (Exception error) when (Failed.Is(error))
{
    Console.Error.WriteLine(error.Message.ReplaceLineEndings(" "));
    return 1;
}

static int Read(string[] args)
{
    var given = new Dictionary<string, List<string>>();
    for (var i = 0; i < args.Length; i += 2)
    {
        if (args[i] is not ("--root" or "--built" or "--commands" or "--units" or "--out" or "--others") || i + 1 == args.Length)
            throw new Failed($"it does not know the word {args[i]}, or its value is missing");
        (given.TryGetValue(args[i], out var known) ? known : given[args[i]] = []).Add(args[i + 1]);
    }
    string One(string name) => given.TryGetValue(name, out var values) ? values[^1] : throw new Failed($"{name} is missing");
    var root = Path.GetFullPath(One("--root"));
    var tree = new Tree(root, given.ContainsKey("--built") ? Path.GetFullPath(One("--built")) : root, [.. given.GetValueOrDefault("--others", []).Select(o => o.Replace('\\', '/').Trim('/'))]);
    var projects = Commands.Load(One("--commands")).Select(c => new Project(tree, c)).ToList();
    var units = File.ReadLines(One("--units")).Where(l => l.Length > 0).Select(l => projects.Find(p => p.Unit == l) ?? throw new Failed($"{l} has no command line; run forma-csharp commands")).ToList();
    var target = One("--out");
    var unread = 0;
    using (var o = new StreamWriter(target + ".part", false, new UTF8Encoding(false)) { NewLine = "\n" })
    {
        foreach (var p in units)
        {
            try
            {
                var (lines, state) = p.Read(projects);
                foreach (var l in lines) o.WriteLine(l);
                o.WriteLine($"Z\t{p.Unit}\t{state}");
            }
            catch (Exception error) when (Failed.Is(error))
            {
                unread++;
                Console.Error.WriteLine($"{p.Unit}: {error.Message.ReplaceLineEndings(" ")}");
            }
        }
    }
    File.Move(target + ".part", target, true);
    return unread == 0 ? 0 : 1;
}

/// Something the caller is told in one line.
sealed class Failed(string message) : Exception(message)
{
    public static bool Is(Exception error) => error is IOException or ArgumentException or JsonException or UnauthorizedAccessException or Failed;
}

/// A file of the tree as a whole. While it is read everyone may write or delete it: an edit goes before a reading.
static class Text
{
    public static byte[] Bytes(string path)
    {
        using var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, 1);
        var all = new MemoryStream();
        file.CopyTo(all);
        return all.ToArray();
    }

    public static XDocument Xml(string path)
    {
        try { return XDocument.Load(new MemoryStream(Bytes(path))); }
        catch (System.Xml.XmlException error) { throw new Failed($"{path}: {error.Message}"); }
    }

    public static SourceText Source(string path)
    {
        var bytes = Bytes(path);
        return SourceText.From(bytes, bytes.Length, Encoding.UTF8, SourceHashAlgorithm.Sha256);
    }
}

/// The compiler's words for a project, as they were when the tree was built.
sealed record Command(string File, string[] Arguments, string[] Words, string[] Beside, Dictionary<string, string> Inputs);

static class Commands
{
    const string Name = "compile_commands.json";

    public static int Keep(string root, string folder, string[] more)
    {
        var found = Run("git", root, null, "ls-files", "-co", "--exclude-standard", "-z", "*.csproj").Split('\0', StringSplitOptions.RemoveEmptyEntries).Order(StringComparer.Ordinal).ToList();
        var kept = new ConcurrentDictionary<string, JsonObject>();
        // More at once would have MSBuild's own processes wait for each other.
        Parallel.ForEach(found, new ParallelOptions { MaxDegreeOfParallelism = 4 }, project =>
        {
            try
            {
                var path = Path.GetFullPath(project, root);
                kept[project] = new JsonObject
                {
                    ["directory"] = Path.GetDirectoryName(path)!.Replace('\\', '/'),
                    ["file"] = path.Replace('\\', '/'),
                    ["arguments"] = new JsonArray([.. Ask(path, more).Select(w => (JsonNode)w!)]),
                    ["words"] = new JsonArray([.. more.Select(w => (JsonNode)w!)]),
                    ["beside"] = new JsonArray([.. Beside(root, project).Select(w => (JsonNode)w!)]),
                    ["inputs"] = new JsonObject(Inputs(root, project).Select(i => KeyValuePair.Create(i.Key, (JsonNode?)i.Value))),
                };
            }
            catch (Failed error) { Console.Error.WriteLine($"left out: {project}: {error.Message}"); }
        });
        Directory.CreateDirectory(folder);
        var all = new JsonArray([.. kept.OrderBy(k => k.Key, StringComparer.Ordinal).Select(k => (JsonNode)k.Value)]);
        File.WriteAllText(Path.Combine(folder, Name), all.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
        Console.WriteLine($"{kept.Count} of {found.Count} projects have their command line in {folder}");
        return kept.IsEmpty ? 1 : 0;
    }

    public static List<Command> Load(string folder)
    {
        string[] Texts(JsonNode? all) => [.. (all as JsonArray ?? []).Select(w => (string)w!)];
        var all = JsonNode.Parse(File.ReadAllText(Path.Combine(folder, Name)))!.AsArray();
        return [.. all.Select(c => new Command((string)c!["file"]!, Texts(c["arguments"]), Texts(c["words"]), Texts(c["beside"]),
            (c["inputs"] as JsonObject ?? []).ToDictionary(i => i.Key, i => (string)i.Value!)))];
    }

    /// The compiler's words for a project. The compiler itself does not run. A file that is never there among what the step
    /// makes: MSBuild would leave the step out, and with it the words, where all it makes is newer than the sources.
    public static string[] Ask(string project, string[] words)
    {
        var told = Items(project, "CscCommandLineArgs", ["-t:Compile", "-p:SkipCompilerExecution=true", "-p:ProvideCommandLineArgs=true", "-p:DesignTimeBuild=true",
            "-p:BuildProjectReferences=false", "-p:NonExistentFile=__NonExistentSubDir__/__NonExistentFile__", .. words]);
        return told.Length > 0 ? told : throw new Failed("MSBuild tells no words for the compiler");
    }

    /// The sources MSBuild has for a project now. Nothing is built for this.
    public static string[] Sources(string project, string[] words) =>
        [.. Items(project, "Compile", words).Select(s => Path.GetFullPath(s.Replace('\\', Path.DirectorySeparatorChar), Path.GetDirectoryName(project)!))];

    /// The one this program runs in: <root>/shared/Microsoft.NETCore.App/<version>.
    static readonly string Dotnet = Path.GetFullPath("../../../dotnet" + (OperatingSystem.IsWindows() ? ".exe" : ""), Path.TrimEndingDirectorySeparator(RuntimeEnvironment.GetRuntimeDirectory()));

    static string[] Items(string project, string item, string[] words)
    {
        var told = Run(Dotnet, Path.GetDirectoryName(project)!, null, ["msbuild", project, "-nologo", "-nodeReuse:false", $"-getItem:{item}", .. words]);
        return [.. JsonNode.Parse(told)!["Items"]![item]!.AsArray().Select(i => (string)i!["Identity"]!)];
    }

    /// Which of the paths git leaves out.
    public static string[] Ignored(string root, ICollection<string> paths) =>
        paths.Count == 0 ? [] : Run("git", root, string.Join('\0', paths) + '\0', "check-ignore", "-z", "--stdin").Split('\0', StringSplitOptions.RemoveEmptyEntries);

    static string Run(string program, string folder, string? input, params string[] words)
    {
        var start = new ProcessStartInfo(program, words) { WorkingDirectory = folder, RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true, CreateNoWindow = true };
        start.Environment["DOTNET_CLI_UI_LANGUAGE"] = "en";
        Process run;
        try { run = Process.Start(start)!; }
        catch (System.ComponentModel.Win32Exception error) { throw new Failed($"{program}: {error.Message}"); }
        using (run)
        {
            var wrong = run.StandardError.ReadToEndAsync();
            var text = run.StandardOutput.ReadToEndAsync();
            if (input is not null) run.StandardInput.Write(input);
            run.StandardInput.Close();
            var told = text.Result;
            run.WaitForExit();
            if (run.ExitCode == 0 || (words[0] == "check-ignore" && run.ExitCode == 1)) return told; // 1: it leaves none of them out
            var said = $"{told}\n{wrong.Result}".Split('\n', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
            var why = Array.Find(said, l => l.Contains(": error ", StringComparison.Ordinal)) ?? string.Join(' ', said);
            throw new Failed($"{Path.GetFileName(program)} ended with {run.ExitCode}: {(why.Length > 500 ? why[..500] : why)}");
        }
    }

    /// The C# files in a project's folder, but for those of a project of its own further in. That can be asked to be one of
    /// `units` as well.
    public static List<string> Beside(string root, string project, ICollection<string>? units = null)
    {
        bool Counts(string other) => units?.Contains(Path.GetRelativePath(root, other).Replace('\\', '/')) ?? true;
        var found = new List<string>();
        void Look(string folder, bool own)
        {
            if (!own && Directory.EnumerateFiles(folder, "*.csproj").Any(Counts)) return;
            found.AddRange(Directory.EnumerateFiles(folder, "*.cs").Select(f => Path.GetRelativePath(root, f).Replace('\\', '/')));
            foreach (var inner in Directory.EnumerateDirectories(folder).Where(d => Path.GetFileName(d) is not ("bin" or "obj" or ".git"))) Look(inner, false);
        }
        Look(Path.GetDirectoryName(Path.GetFullPath(project, root))!, true);
        found.Sort(StringComparer.Ordinal);
        return found;
    }

    /// The files that say how a project is built, with the SHA-256 of each.
    public static Dictionary<string, string> Inputs(string root, string project)
    {
        var found = new Dictionary<string, string>();
        void Take(string path)
        {
            var rel = Path.GetRelativePath(root, path).Replace('\\', '/');
            if (rel.StartsWith("../", StringComparison.Ordinal) || Path.IsPathRooted(rel) || !File.Exists(path) || !found.TryAdd(rel, Sum(path))) return;
            // A name put together from more than the folder of the file is not looked for.
            foreach (var import in Text.Xml(path).Descendants().Where(e => e.Name.LocalName == "Import"))
            {
                var name = ((string?)import.Attribute("Project"))?.Replace("$(MSBuildThisFileDirectory)", Path.GetDirectoryName(path) + "/", StringComparison.OrdinalIgnoreCase);
                if (name is not null && !name.Contains("$(", StringComparison.Ordinal)) Take(Path.GetFullPath(name.Replace('\\', '/'), Path.GetDirectoryName(path)!));
            }
        }
        var file = Path.GetFullPath(project, root);
        Take(file);
        foreach (var name in new[] { "Directory.Build.props", "Directory.Build.targets", "Directory.Packages.props" })
        {
            for (var folder = Path.GetDirectoryName(file); folder is not null; folder = Path.GetDirectoryName(folder))
            {
                if (!File.Exists(Path.Combine(folder, name))) continue;
                Take(Path.Combine(folder, name));
                break; // MSBuild takes the nearest one
            }
        }
        return found;
    }

    public static string Sum(string path) => Convert.ToHexStringLower(SHA256.HashData(Text.Bytes(path)));
}

/// Who calls whom by the instructions the compiler has made. Its own names for what it takes apart (lambdas, iterators,
/// async methods, local functions) are led back to the method they were written in.
static class Made
{
    static readonly Dictionary<int, OpCodeKind> Codes = typeof(System.Reflection.Emit.OpCodes).GetFields(BindingFlags.Public | BindingFlags.Static)
        .Select(f => (System.Reflection.Emit.OpCode)f.GetValue(null)!).ToDictionary(c => (int)(ushort)c.Value, c => new OpCodeKind(c.Name!, c.OperandType));

    readonly record struct OpCodeKind(string Name, System.Reflection.Emit.OperandType Operand);

    public static void Tell(string assembly)
    {
        using var file = new PEReader(File.OpenRead(assembly));
        var data = file.GetMetadataReader();
        foreach (var handle in data.MethodDefinitions)
        {
            var method = data.GetMethodDefinition(handle);
            if (method.RelativeVirtualAddress == 0) continue;
            var from = Name(data, method.GetDeclaringType(), data.GetString(method.Name));
            if (from is null) continue;
            Console.WriteLine($"B\t{from}");
            var code = file.GetMethodBody(method.RelativeVirtualAddress).GetILReader();
            while (code.RemainingBytes > 0)
            {
                int value = code.ReadByte();
                if (value == 0xFE) value = 0xFE00 | code.ReadByte();
                var kind = Codes[value];
                switch (kind.Operand)
                {
                    case System.Reflection.Emit.OperandType.InlineNone: break;
                    case System.Reflection.Emit.OperandType.ShortInlineBrTarget or System.Reflection.Emit.OperandType.ShortInlineI or System.Reflection.Emit.OperandType.ShortInlineVar: code.ReadByte(); break;
                    case System.Reflection.Emit.OperandType.InlineVar: code.ReadInt16(); break;
                    case System.Reflection.Emit.OperandType.InlineI8 or System.Reflection.Emit.OperandType.InlineR: code.ReadInt64(); break;
                    case System.Reflection.Emit.OperandType.InlineSwitch: for (var n = code.ReadInt32(); n > 0; n--) code.ReadInt32(); break;
                    case System.Reflection.Emit.OperandType.InlineMethod:
                        var to = Target(data, MetadataTokens.EntityHandle(code.ReadInt32()));
                        if (kind.Name is "call" or "callvirt" or "newobj" && to is not null) Console.WriteLine($"C\t{from}\t{to}");
                        break;
                    default: code.ReadInt32(); break;
                }
            }
        }
    }

    static string? Target(MetadataReader data, EntityHandle handle)
    {
        if (handle.Kind == HandleKind.MethodSpecification) handle = data.GetMethodSpecification((MethodSpecificationHandle)handle).Method;
        if (handle.Kind == HandleKind.MethodDefinition)
        {
            var method = data.GetMethodDefinition((MethodDefinitionHandle)handle);
            return Name(data, method.GetDeclaringType(), data.GetString(method.Name));
        }
        var member = data.GetMemberReference((MemberReferenceHandle)handle);
        var type = member.Parent;
        if (type.Kind == HandleKind.TypeSpecification)
        {
            // A member of a generic type is named through the type it is made with.
            var made = data.GetBlobReader(data.GetTypeSpecification((TypeSpecificationHandle)type).Signature);
            if (made.ReadSignatureTypeCode() != SignatureTypeCode.GenericTypeInstance) return null;
            made.ReadCompressedInteger();
            type = made.ReadTypeHandle();
        }
        var name = data.GetString(member.Name);
        if (type.Kind == HandleKind.TypeDefinition) return Name(data, (TypeDefinitionHandle)type, name);
        if (type.Kind != HandleKind.TypeReference) return null;
        var other = data.GetTypeReference((TypeReferenceHandle)type);
        return $"{data.GetString(other.Namespace)}.{data.GetString(other.Name).Split('`')[0]}.{Shown(name, data.GetString(other.Name).Split('`')[0])}";
    }

    /// Nothing for what makes an object of a type of the compiler's own.
    static string? Name(MetadataReader data, TypeDefinitionHandle handle, string method)
    {
        var types = new List<string>();
        var space = "";
        for (var at = handle; !at.IsNil;)
        {
            var type = data.GetTypeDefinition(at);
            types.Insert(0, data.GetString(type.Name));
            space = data.GetString(type.Namespace);
            at = type.GetDeclaringType();
        }
        // The code of an iterator or an async method stands in a type <M>d__1, that of a lambda in a method <M>b__0 of a type <>c.
        var own = types.FindIndex(t => t.StartsWith('<') && !t.StartsWith("<>", StringComparison.Ordinal));
        var made = types.FindIndex(t => t.StartsWith('<'));
        if (made >= 0 && method is (".ctor" or ".cctor")) return null;
        var (written, inner) = Written(own >= 0 ? types[own] : method);
        if (made >= 0) types.RemoveRange(made, types.Count - made);
        types = [.. types.Select(t => t.Split('`')[0])];
        return string.Join('.', [.. space.Length > 0 ? new[] { space } : [], .. types, Shown(written, types.Count > 0 ? types[^1] : "")]) + inner;
    }

    /// The method a name of the compiler's own comes from, and the local function in it: <M>g__F|0_1, <M>b__0, <<M>b__0>d.
    static (string Method, string Inner) Written(string name)
    {
        if (!name.StartsWith('<')) return (name, "");
        var (depth, end) = (0, 0);
        for (; end < name.Length; end++)
        {
            if (name[end] == '<') depth++;
            if (name[end] == '>' && --depth == 0) break;
        }
        var rest = name[(end + 1)..];
        if (rest == "$") return (name, ""); // the statements of a program without a class
        var (method, inner) = Written(name[1..end]);
        return (method, rest.StartsWith("g__", StringComparison.Ordinal) ? $"{inner}.{rest[3..rest.IndexOf('|')]}" : inner);
    }

    /// A method's name as the facts have it.
    static string Shown(string method, string type)
    {
        if (method is ".ctor" or ".cctor") return type;
        method = method[(method.LastIndexOf('.') + 1)..];
        foreach (var (before, after) in new[] { ("get_", ".get"), ("set_", ".set"), ("add_", ".add"), ("remove_", ".remove") })
        {
            if (method.StartsWith(before, StringComparison.Ordinal)) return (method[before.Length..] is var name && name == "Item" ? "this" : name) + after;
        }
        return method;
    }
}

sealed class Tree(string root, string built, string[] others)
{
    readonly ConcurrentDictionary<string, string> _known = new();
    public string Root => root;
    public string Built => built;
    /// The path from the root of the tree, or nothing for a file of others. What a build has made may stand only in the tree
    /// that was built.
    public string Ours(string path) => _known.GetOrAdd(path, p =>
    {
        if (p.Length == 0 || !Path.IsPathRooted(p)) return "";
        return Within(p) is { } rel && !others.Any(o => rel.StartsWith(o + "/", StringComparison.Ordinal)) ? rel : "";
    });

    /// The path from the root of either tree; nothing for one that stands elsewhere.
    public string? Within(string path)
    {
        foreach (var tree in new[] { root, built })
        {
            var rel = Path.GetRelativePath(tree, Path.GetFullPath(path)).Replace('\\', '/');
            if (!rel.StartsWith("../", StringComparison.Ordinal) && !Path.IsPathRooted(rel)) return rel;
        }
        return null;
    }
}

sealed class Loader : IAnalyzerAssemblyLoader
{
    readonly ConcurrentDictionary<string, string> _at = new(StringComparer.OrdinalIgnoreCase);
    readonly AssemblyLoadContext _context = new("generators");
    public Loader() => _context.Resolving += (c, name) =>
        AssemblyLoadContext.Default.Assemblies.FirstOrDefault(a => a.GetName().Name == name.Name) ?? (_at.TryGetValue(name.Name!, out var p) ? c.LoadFromAssemblyPath(p) : null);
    public void AddDependencyLocation(string fullPath) => _at.TryAdd(Path.GetFileNameWithoutExtension(fullPath), fullPath);
    public Assembly LoadFromPath(string fullPath) { AddDependencyLocation(fullPath); return _context.LoadFromAssemblyPath(fullPath); }
}

sealed class Extra(string path) : AdditionalText
{
    public override string Path => path;
    public override SourceText? GetText(CancellationToken stop = default) => Text.Source(path);
}

sealed class Options(ImmutableDictionary<string, string> values) : AnalyzerConfigOptions
{
    public override bool TryGetValue(string key, [System.Diagnostics.CodeAnalysis.NotNullWhen(true)] out string? value) => values.TryGetValue(key, out value);
    public override IEnumerable<string> Keys => values.Keys;
}

sealed class Settings(AnalyzerConfigSet set) : AnalyzerConfigOptionsProvider
{
    public override AnalyzerConfigOptions GlobalOptions { get; } = new Options(set.GlobalConfigOptions.AnalyzerOptions);
    public override AnalyzerConfigOptions GetOptions(SyntaxTree tree) => new Options(set.GetOptionsForSourcePath(tree.FilePath).AnalyzerOptions);
    public override AnalyzerConfigOptions GetOptions(AdditionalText text) => new Options(set.GetOptionsForSourcePath(text.Path).AnalyzerOptions);
}

sealed class Project
{
    static readonly Loader Loading = new();
    static readonly ConcurrentDictionary<string, MetadataReference> Libraries = new(StringComparer.OrdinalIgnoreCase);
    static readonly ConcurrentDictionary<(string, string), SyntaxTree> Parsed = new();
    readonly Tree _tree;
    readonly Command _command;
    readonly HashSet<Project> _uses = [];
    CSharpCommandLineArguments? _asked;
    string[] _sources = [];
    readonly HashSet<string> _gone = [];
    CSharpCompilation? _made;
    HashSet<SyntaxTree> _generated = [];
    readonly string _path;
    public string Unit { get; }
    public string Name { get; }

    public Project(Tree tree, Command command)
    {
        (_tree, _command) = (tree, command);
        _path = Path.GetFullPath(command.File);
        Unit = tree.Ours(_path);
        var named = command.Arguments.FirstOrDefault(w => w.StartsWith("/out:", StringComparison.Ordinal))?["/out:".Length..].Trim('"') ?? Unit;
        Name = Path.GetFileNameWithoutExtension(named.Replace('\\', '/'));
    }

    readonly Dictionary<string, string> _builds = [];

    string Found(string path) => Path.GetFullPath(path, Path.GetDirectoryName(_path)!) is var full && _builds.TryGetValue(full, out var there) ? there : full;

    /// Whether it is there. What is not is left out, and the rest of the project read with errors.
    bool Is(string path)
    {
        if (File.Exists(path)) return true;
        if (_gone.Add(path)) Console.Error.WriteLine($"{Unit} names a file that isn't there: {path}");
        return false;
    }

    /// What a build has made, and git therefore leaves out, stands only in the tree that was built.
    void Make(List<string> paths)
    {
        var missing = paths.Select(Found).Distinct().Where(p => !File.Exists(p)).ToDictionary(p => Path.GetRelativePath(_tree.Root, p).Replace('\\', '/'));
        foreach (var gone in missing.Keys.Where(m => m.StartsWith("../", StringComparison.Ordinal) || Path.IsPathRooted(m) || !File.Exists(Path.Combine(_tree.Built, m))).ToList()) missing.Remove(gone);
        foreach (var rel in Commands.Ignored(_tree.Built, missing.Keys)) _builds[missing[rel]] = Path.GetFullPath(rel, _tree.Built);
    }

    /// The compiler's words as they are now. What was kept holds as long as nothing that says how the project is built has
    /// changed; when only a file has come or gone beside it, MSBuild is asked for the sources and not for the rest.
    CSharpCommandLineArguments Given()
    {
        if (_asked is not null) return _asked;
        var words = _command.Arguments;
        var folder = Path.GetDirectoryName(_path)!;
        var same = Commands.Inputs(_tree.Root, Unit) is var now && now.Count == _command.Inputs.Count && now.All(i => _command.Inputs.GetValueOrDefault(i.Key) == i.Value);
        if (!same)
        {
            try { words = Commands.Ask(_path, _command.Words); }
            catch (Failed error) { throw new Failed($"{Unit} is built another way than when its command line was kept, and MSBuild says of it now: {error.Message}"); }
        }
        _asked = CSharpCommandLineParser.Default.Parse(words, folder, null);
        var sources = _asked.SourceFiles.Select(f => Path.GetFullPath(f.Path));
        Make([.. sources, .. _asked.MetadataReferences.Select(r => r.Reference), .. _asked.AnalyzerReferences.Select(a => a.FilePath), .. _asked.AnalyzerConfigPaths, .. _asked.AdditionalFiles.Select(f => f.Path)]);
        if (same && !Commands.Beside(_tree.Root, Unit).SequenceEqual(_command.Beside)) sources = sources.Where(f => File.Exists(Found(f))).Concat(Commands.Sources(_path, _command.Words));
        _sources = [.. sources.Select(Found).Distinct()]; // the compiler takes a file named twice once (CS2002)
        _sources = [.. _sources.Where(Is)];
        return _asked;
    }

    public CSharpCompilation Compile(List<Project> all)
    {
        if (_made is not null) return _made;
        var given = Given();
        var parse = given.ParseOptions;
        var key = string.Join(';', parse.PreprocessorSymbolNames) + parse.LanguageVersion + string.Join(';', parse.Features);
        var trees = new SyntaxTree[_sources.Length];
        Parallel.For(0, trees.Length, i =>
        {
            trees[i] = Parsed.GetOrAdd((_sources[i], key), k =>
            {
                return CSharpSyntaxTree.ParseText(Text.Source(k.Item1), parse, k.Item1);
            });
        });
        var references = new List<MetadataReference>();
        foreach (var r in given.MetadataReferences)
        {
            // A project of ours that this one uses is taken from its source, so that a call into it names the function there.
            var name = Path.GetFileNameWithoutExtension(r.Reference);
            var other = all.Find(p => p != this && p.Name == name && _tree.Within(Found(r.Reference)) is not null);
            if (other is not null) _uses.Add(other);
            if (other is not null) references.Add(other.Compile(all).ToMetadataReference(r.Properties.Aliases, r.Properties.EmbedInteropTypes));
            else if (Is(Found(r.Reference))) references.Add(Libraries.GetOrAdd(Found(r.Reference), p => MetadataReference.CreateFromFile(p)));
        }
        var made = CSharpCompilation.Create(Name, trees, references, given.CompilationOptions.WithConcurrentBuild(true));
        var before = trees.ToHashSet();
        var analyzers = given.AnalyzerReferences.Select(a => Found(a.FilePath)).Where(Is).Select(a => new AnalyzerFileReference(a, Loading)).ToList();
        foreach (var a in analyzers) Loading.AddDependencyLocation(a.FullPath);
        var generators = analyzers.SelectMany(a => a.GetGenerators(LanguageNames.CSharp)).ToList();
        if (generators.Count > 0)
        {
            var configs = AnalyzerConfigSet.Create(given.AnalyzerConfigPaths.Select(Found).Where(Is).Select(p => AnalyzerConfig.Parse(Text.Source(p), p)).ToImmutableArray());
            var driver = CSharpGeneratorDriver.Create(generators, given.AdditionalFiles.Select(f => Found(f.Path)).Where(Is).Select(f => (AdditionalText)new Extra(f)), parse, new Settings(configs));
            driver.RunGeneratorsAndUpdateCompilation(made, out var after, out var said);
            foreach (var d in said.Where(d => d.Severity == DiagnosticSeverity.Error)) Console.Error.WriteLine($"{Unit}: {d}");
            made = (CSharpCompilation)after;
        }
        _generated = made.SyntaxTrees.Where(t => !before.Contains(t)).ToHashSet();
        return _made = made;
    }

    public (List<string>, string) Read(List<Project> all)
    {
        var made = Compile(all);
        var lines = new ConcurrentDictionary<string, bool>();
        var facts = new Facts(_tree, made, lines, _generated);
        var state = _gone.Count == 0 ? "whole" : "errors";
        var wrong = 0;
        Parallel.ForEach(made.SyntaxTrees, t =>
        {
            var file = _tree.Ours(t.FilePath);
            if (file.Length == 0 && !_generated.Contains(t)) return;
            var model = made.GetSemanticModel(t);
            new Walk(facts, model, file).Visit(t.GetRoot());
            foreach (var d in model.GetDiagnostics().Where(d => d.Severity == DiagnosticSeverity.Error && !d.IsWarningAsError))
            {
                Interlocked.Increment(ref wrong);
                if (Interlocked.Exchange(ref state, "errors") == "whole") Console.Error.WriteLine($"{Unit}: {d}");
            }
            if (file.Length > 0) lines.TryAdd($"H\t{file}\t{Convert.ToHexStringLower(SHA256.HashData(Text.Bytes(t.FilePath)))}", true);
        });
        if (wrong > 0) Console.Error.WriteLine($"{Unit}: {wrong} errors");
        facts.Implementations();
        void Has(string rel, string path) => lines.TryAdd($"H\t{rel}\t{Commands.Sum(path)}", true);
        foreach (var input in Commands.Inputs(_tree.Root, Unit)) lines.TryAdd($"H\t{input.Key}\t{input.Value}", true);
        // What a project of ours means that this one uses can change what is called here.
        var used = new HashSet<Project>();
        void Use(Project p) { foreach (var u in p._uses.Where(used.Add)) Use(u); }
        Use(this);
        foreach (var source in used.SelectMany(p => p._sources)) if (_tree.Ours(source) is { Length: > 0 } rel) Has(rel, source);
        // Without a hash: the project is to be read anew once the file is there.
        foreach (var gone in _gone.Select(_tree.Ours).Where(g => g.Length > 0)) lines.TryAdd($"H\t{gone}\t", true);
        // A file in its folder that it does not compile. Those of a project further in without a command line are among them:
        // nobody else tells of them, and the server waits until every file has been looked at.
        var own = _sources.Select(_tree.Ours).ToHashSet();
        foreach (var rel in Commands.Beside(_tree.Root, Unit, all.Select(p => p.Unit).ToHashSet()).Where(f => !own.Contains(f)))
        {
            var path = Path.Combine(_tree.Root, rel);
            Has(rel, path);
            // What follows the last line's end is no line.
            var rows = Text.Source(path).Lines;
            lines.TryAdd($"S\t{rel}\t1\t{Math.Max(1, rows[^1].Span.IsEmpty ? rows.Count - 1 : rows.Count)}", true);
        }
        var sorted = lines.Keys.ToList();
        sorted.Sort(StringComparer.Ordinal);
        return (sorted, state);
    }
}

sealed class Facts(Tree tree, CSharpCompilation made, ConcurrentDictionary<string, bool> lines, HashSet<SyntaxTree> generated)
{
    static readonly SymbolDisplayFormat Shown = new(typeQualificationStyle: SymbolDisplayTypeQualificationStyle.NameAndContainingTypesAndNamespaces,
        memberOptions: SymbolDisplayMemberOptions.IncludeContainingType);
    static readonly SymbolDisplayFormat Short = new(typeQualificationStyle: SymbolDisplayTypeQualificationStyle.NameOnly, genericsOptions: SymbolDisplayGenericsOptions.IncludeTypeParameters,
        memberOptions: SymbolDisplayMemberOptions.IncludeParameters | SymbolDisplayMemberOptions.IncludeType | SymbolDisplayMemberOptions.IncludeRef,
        parameterOptions: SymbolDisplayParameterOptions.IncludeType | SymbolDisplayParameterOptions.IncludeName | SymbolDisplayParameterOptions.IncludeParamsRefOut,
        miscellaneousOptions: SymbolDisplayMiscellaneousOptions.UseSpecialTypes);
    static readonly SymbolDisplayFormat Whole = SymbolDisplayFormat.CSharpErrorMessageFormat;
    readonly ConcurrentDictionary<ISymbol, string> _ids = new(SymbolEqualityComparer.Default);

    /// Another project of ours tells of what it declares itself.
    bool Told(ISymbol s) => SymbolEqualityComparer.Default.Equals(s.ContainingAssembly, made.Assembly) || !s.DeclaringSyntaxReferences.Any(r =>
        r.GetSyntax() is not ParameterSyntax and var node && !(s is IMethodSymbol && node is TypeDeclarationSyntax)); // but not of what stands there without a declaration of its own

    public void Say(params string[] fields) => lines.TryAdd(string.Join('\t', fields.Select(f => f.AsSpan().ContainsAny('\t', '\n', '\r') ? f.Replace('\t', ' ').Replace('\n', ' ').Replace("\r", "", StringComparison.Ordinal) : f)), true);

    public (string File, int Line) Place(Location at)
    {
        if (!at.IsInSource) return ("", 0);
        var file = tree.Ours(at.SourceTree!.FilePath);
        return (file, file.Length == 0 ? 0 : at.GetLineSpan().StartLinePosition.Line + 1);
    }

    static string N(int n) => n.ToString(CultureInfo.InvariantCulture);

    /// Where a symbol stands. One written in several parts stands in the one of ours with the shortest path (X.cs before
    /// X.Part.cs), then the first by name: the order in which a project lists its files differs from system to system.
    Location? At(ISymbol s) => s.Locations.Where(l => l.IsInSource).OrderBy(l => Place(l).File.Length == 0).ThenBy(l => Place(l).File.Length).ThenBy(l => Place(l).File, StringComparer.Ordinal).ThenBy(l => l.SourceSpan.Start).FirstOrDefault();

    /// The function as it is written: of an instance the generic one, of an extension the static one, of a partial one its first part.
    public static IMethodSymbol Written(IMethodSymbol m)
    {
        m = (m.ReducedFrom ?? m).OriginalDefinition;
        return m.PartialDefinitionPart ?? m;
    }

    static bool HasBody(IMethodSymbol m) => m.DeclaringSyntaxReferences.Any(r => r.GetSyntax() switch
    {
        BaseMethodDeclarationSyntax b => b.Body is not null || b.ExpressionBody is not null,
        AccessorDeclarationSyntax a => a.Body is not null || a.ExpressionBody is not null,
        ArrowExpressionClauseSyntax => true,
        LocalFunctionStatementSyntax => true,
        TypeDeclarationSyntax => true, // a primary constructor
        CompilationUnitSyntax => true,
        _ => false,
    });

    /// A property without code of its own and without another that could stand in its place is a thing that is read and written.
    public static bool Plain(IPropertySymbol p)
    {
        p = p.OriginalDefinition;
        if (p.IsVirtual || p.IsAbstract || p.IsOverride || p.ContainingType.TypeKind == TypeKind.Interface || p.IsIndexer) return false;
        if ((p.GetMethod is { } g && HasBody(g)) || (p.SetMethod is { } s && HasBody(s))) return false;
        if (p.ExplicitInterfaceImplementations.Length > 0 || p.DeclaringSyntaxReferences.Length == 0) return false;
        return !p.ContainingType.AllInterfaces.Any(i => i.GetMembers(p.Name).Any(m => SymbolEqualityComparer.Default.Equals(p.ContainingType.FindImplementationForInterfaceMember(m), p)));
    }

    /// The name by which a fact names a function of ours; empty for one of others.
    public string Id(IMethodSymbol? given)
    {
        if (given is null) return "";
        var m = Written(given);
        return _ids.GetOrAdd(m, _ => Make(m));
    }

    string Make(IMethodSymbol m)
    {
        // The part with the body, unless a generator wrote that one.
        if (m.PartialImplementationPart is { } body && body.Locations.Any(l => l.IsInSource && Place(l).File.Length > 0)) m = body;
        var at = At(m);
        if (at is null || m.MethodKind == MethodKind.DelegateInvoke) return "";
        var (file, line) = Place(at);
        if (file.Length == 0) return "";
        var span = m.DeclaringSyntaxReferences.FirstOrDefault()?.GetSyntax();
        var arrow = m.AssociatedSymbol is IPropertySymbol && span is ArrowExpressionClauseSyntax;
        var node = arrow ? span!.Parent! : span;
        var primary = node is TypeDeclarationSyntax;
        int first = line, last = line;
        if (node is not null && !primary)
        {
            var s = node.GetLocation().GetLineSpan();
            (first, last) = (s.StartLinePosition.Line + 1, s.EndLinePosition.Line + 1);
        }
        var flags = "";
        if (HasBody(m) || (!m.IsAbstract && !m.IsExtern)) flags += "d";
        if (m.IsVirtual || m.IsAbstract || m.IsOverride || m.ContainingType?.TypeKind == TypeKind.Interface) flags += "v";
        if (m.IsGenericMethod || m.ContainingType?.IsGenericType == true) flags += "t";
        if (m.MethodKind == MethodKind.AnonymousFunction) flags += "l";
        if (m.IsImplicitlyDeclared) flags += "i";
        if (m.GetAttributes().Any(a => a.AttributeClass?.Name == "UnmanagedCallersOnlyAttribute")) flags += "c";
        string id, name;
        if (m.MethodKind == MethodKind.AnonymousFunction)
        {
            id = $"cs|lambda@{file}:{N(first)}:{N(at.GetLineSpan().StartLinePosition.Character + 1)}";
            name = "lambda";
        }
        else if (m.MethodKind == MethodKind.LocalFunction)
        {
            var around = m.ContainingSymbol;
            while (around is IMethodSymbol { MethodKind: MethodKind.AnonymousFunction }) around = around.ContainingSymbol;
            id = $"cs|{around.OriginalDefinition.GetDocumentationCommentId() ?? around.Name}/{m.Name}@@{file}:{N(line)}";
            name = $"{Name(around)}.{m.Name}";
        }
        else
        {
            // One file is often compiled into several programs: it is one function, so the file and not the assembly tells it apart.
            id = $"cs|{m.GetDocumentationCommentId() ?? m.ToDisplayString(Whole)}@@{file}";
            if (m.ContainingType is { IsFileLocal: true }) id += ":" + N(line);
            name = Name(m);
        }
        if (!Told(m)) return id;
        if (m.GetDllImportData() is { } import) Say("G", "c", import.EntryPointName ?? m.Name, "uses", id, file, N(first));
        else if (m.GetAttributes().FirstOrDefault(a => a.AttributeClass?.Name == "LibraryImportAttribute") is { } asked)
            Say("G", "c", asked.NamedArguments.FirstOrDefault(a => a.Key == "EntryPoint").Value.Value as string ?? m.Name, "uses", id, file, N(first));
        Say("F", id, file, N(first), N(last), flags.Length == 0 ? "-" : flags, name, m.ToDisplayString(Short));
        return id;
    }

    static string Name(ISymbol s) => s switch
    {
        IMethodSymbol { AssociatedSymbol: IPropertySymbol p } m => p.ContainingType.ToDisplayString(Shown) + "." + (p.IsIndexer ? "this" : p.Name.Split('.')[^1]) + (m.MethodKind == MethodKind.PropertyGet ? ".get" : ".set"),
        IMethodSymbol { AssociatedSymbol: IEventSymbol e } m => e.ContainingType.ToDisplayString(Shown) + "." + e.Name + (m.MethodKind == MethodKind.EventAdd ? ".add" : ".remove"),
        IMethodSymbol { MethodKind: MethodKind.Constructor or MethodKind.StaticConstructor } m => m.ContainingType.ToDisplayString(Shown) + "." + m.ContainingType.Name,
        IMethodSymbol m when m.ContainingType is not null => m.ContainingType.ToDisplayString(Shown) + "." + m.Name.Split('.')[^1],
        _ => s.ToDisplayString(Shown),
    };

    public static string Outside(IMethodSymbol m) => Written(m).ToDisplayString(Whole);

    /// A type, field, constant or property of ours.
    public string Thing(ISymbol given)
    {
        var s = given.OriginalDefinition;
        if (s is IFieldSymbol { AssociatedSymbol: { } of }) s = of;
        if (s is IFieldSymbol { CorrespondingTupleField: not null } || s is ITypeParameterSymbol || s is ITypeSymbol { IsAnonymousType: true } || s.ContainingType is { IsAnonymousType: true }) return ""; // an anonymous type is one for all files that write the same
        return _ids.GetOrAdd(s, _ =>
        {
            var at = At(s);
            if (at is null) return "";
            var (file, line) = Place(at);
            if (file.Length == 0) return "";
            var id = $"cs|{s.GetDocumentationCommentId() ?? s.ToDisplayString(Whole)}@@{file}";
            var kind = s switch { ITypeSymbol => "type", IFieldSymbol { IsConst: true } => "constant", _ => "field" };
            if (Told(s)) Say("N", id, file, N(line), kind, s.ToDisplayString(Shown), "-");
            return id;
        });
    }

    /// Who stands in for whom: overrides, and what a type has for each member of its interfaces.
    public void Implementations()
    {
        void Pair(IMethodSymbol? has, IMethodSymbol? asked)
        {
            if (has is null || asked is null) return;
            var id = Id(has);
            if (id.Length == 0) return;
            var to = Id(asked);
            if (to == id) return;
            if (to.Length > 0) Say("O", id, to); else Say("I", id, Outside(asked));
        }
        IEnumerable<IMethodSymbol?> Methods(ISymbol s) => s switch
        {
            IMethodSymbol m => [m],
            IPropertySymbol p => [p.GetMethod, p.SetMethod],
            IEventSymbol e => [e.AddMethod, e.RemoveMethod],
            _ => [],
        };
        void Type(INamedTypeSymbol t)
        {
            foreach (var inner in t.GetTypeMembers()) Type(inner);
            if (!t.Locations.Any(l => l.IsInSource && (tree.Ours(l.SourceTree!.FilePath).Length > 0 || generated.Contains(l.SourceTree!)))) return;
            foreach (var m in t.GetMembers().OfType<IMethodSymbol>())
            {
                if (m.IsOverride && !m.IsImplicitlyDeclared) Pair(m, m.OverriddenMethod);
            }
            if (t.TypeKind == TypeKind.Interface) return;
            foreach (var face in t.AllInterfaces)
            {
                foreach (var asked in face.GetMembers().Where(m => m is IMethodSymbol { AssociatedSymbol: null } or IPropertySymbol or IEventSymbol))
                {
                    var has = t.FindImplementationForInterfaceMember(asked);
                    if (has is null || has.IsImplicitlyDeclared) continue;
                    foreach (var (a, b) in Methods(has).Zip(Methods(asked)))
                    {
                        if (a is not null && b is not null && !SymbolEqualityComparer.Default.Equals(a.ContainingType.OriginalDefinition, b.ContainingType.OriginalDefinition)) Pair(a, b);
                    }
                }
            }
        }
        void Space(INamespaceSymbol s)
        {
            foreach (var t in s.GetTypeMembers()) Type(t);
            foreach (var n in s.GetNamespaceMembers()) Space(n);
        }
        Space(made.Assembly.GlobalNamespace);
    }
}

/// One file: the syntax gives what is declared and named, the operations give what is called.
sealed class Walk(Facts facts, SemanticModel model, string file) : CSharpSyntaxWalker(SyntaxWalkerDepth.StructuredTrivia)
{
    readonly Stack<string> _around = new();
    readonly HashSet<IOperation> _written = [];

    string From => _around.Count > 0 ? _around.Peek() : file.Length > 0 ? "outside:" + file : "other:made by the compiler";
    static string N(int n) => n.ToString(CultureInfo.InvariantCulture);

    int Line(SyntaxNode n) => n.SyntaxTree.GetLineSpan(n.Span).StartLinePosition.Line + 1;

    /// The word that names what is called: that is the line people look at.
    static SyntaxNode Word(SyntaxNode n) => n switch
    {
        InvocationExpressionSyntax i => Word(i.Expression),
        MemberAccessExpressionSyntax m => m.Name,
        MemberBindingExpressionSyntax b => b.Name,
        ConditionalAccessExpressionSyntax c => Word(c.WhenNotNull),
        ParenthesizedExpressionSyntax p => Word(p.Expression),
        PostfixUnaryExpressionSyntax { RawKind: (int)SyntaxKind.SuppressNullableWarningExpression } p => Word(p.Operand),
        PrimaryConstructorBaseTypeSyntax p => Word(p.Type),
        GenericNameSyntax => n,
        QualifiedNameSyntax q => q.Right,
        ObjectCreationExpressionSyntax o => Word(o.Type),
        AliasQualifiedNameSyntax a => a.Name,
        _ => n,
    };

    void Edge(IMethodSymbol? to, string kind, SyntaxNode at, bool open = false)
    {
        if (to is null) return;
        var id = facts.Id(to);
        var line = file.Length == 0 ? 0 : Line(Word(at));
        if (id.Length > 0)
        {
            facts.Say("E", From, id, open ? "virtual" : kind, file.Length == 0 ? "-" : file, N(line), "-");
            return;
        }
        if (file.Length == 0) return;
        var name = to.AssociatedSymbol?.Name ?? (to.MethodKind == MethodKind.Constructor ? to.ContainingType.Name : to.Name);
        facts.Say("X", From, file, N(line), name);
        if (open) facts.Say("P", From, file, N(line), Facts.Outside(to));
    }

    static bool Open(IMethodSymbol m, IOperation? on)
    {
        if (m.IsStatic) return m.IsAbstract || m.IsVirtual;
        if (!(m.IsVirtual || m.IsAbstract || m.IsOverride) || m.IsSealed || m.ContainingType.IsSealed || m.ContainingType.IsValueType) return false;
        if (on is IInstanceReferenceOperation { Syntax: BaseExpressionSyntax }) return false;
        return on?.Type is not { } t || !(t.IsSealed || t.IsValueType);
    }

    public override void Visit(SyntaxNode? node)
    {
        if (node is null) return;
        Declared(node);
        // Only where a tree of operations begins: asking inside one binds the whole body again.
        var operation = node switch
        {
            BaseMethodDeclarationSyntax or AccessorDeclarationSyntax or AttributeSyntax or PrimaryConstructorBaseTypeSyntax => model.GetOperation(node),
            CompilationUnitSyntax c when c.Members.Any(m => m is GlobalStatementSyntax) => model.GetOperation(node),
            ArrowExpressionClauseSyntax { Parent: BasePropertyDeclarationSyntax } => model.GetOperation(node),
            EqualsValueClauseSyntax { Parent: ParameterSyntax or EnumMemberDeclarationSyntax or PropertyDeclarationSyntax or VariableDeclaratorSyntax { Parent.Parent: BaseFieldDeclarationSyntax } } => model.GetOperation(node),
            _ => null,
        };
        if (operation is { Parent: null } || (operation is not null && node is PrimaryConstructorBaseTypeSyntax))
        {
            var owner = Owner(node);
            if (owner.Length > 0) _around.Push(owner);
            Operation(operation);
            if (owner.Length > 0) _around.Pop();
        }
        var function = file.Length == 0 && node is not CompilationUnitSyntax ? "" : Function(node);
        if (function.Length > 0) _around.Push(function);
        base.Visit(node);
        if (function.Length > 0) _around.Pop();
    }

    string Function(SyntaxNode node) => node switch
    {
        BaseMethodDeclarationSyntax or LocalFunctionStatementSyntax or AccessorDeclarationSyntax => Code(model.GetDeclaredSymbol(node) as IMethodSymbol),
        ArrowExpressionClauseSyntax { Parent: PropertyDeclarationSyntax or IndexerDeclarationSyntax } a => Code((model.GetDeclaredSymbol(a.Parent!) as IPropertySymbol)?.GetMethod),
        _ => "",
    };

    string Code(IMethodSymbol? m) => m is null || (m.AssociatedSymbol is IPropertySymbol p && Facts.Plain(p)) ? "" : facts.Id(m);

    /// The function an operation without parent belongs to.
    string Owner(SyntaxNode node) => node switch
    {
        PrimaryConstructorBaseTypeSyntax { Parent.Parent: TypeDeclarationSyntax t } => facts.Id((model.GetDeclaredSymbol(t) as INamedTypeSymbol)?.InstanceConstructors.FirstOrDefault(c => c.DeclaringSyntaxReferences.Any(r => r.GetSyntax() == t))),
        CompilationUnitSyntax c => facts.Id(model.GetDeclaredSymbol(c) as IMethodSymbol),
        _ => Function(node),
    };

    void Declared(SyntaxNode node)
    {
        if (file.Length == 0) return;
        switch (node)
        {
            case BaseMethodDeclarationSyntax m:
                facts.Id(model.GetDeclaredSymbol(m) as IMethodSymbol);
                break;
            case AccessorDeclarationSyntax a:
                Code(model.GetDeclaredSymbol(a) as IMethodSymbol);
                break;
            case BaseTypeDeclarationSyntax t:
                var type = model.GetDeclaredSymbol(t) as INamedTypeSymbol;
                if (type is null) break;
                facts.Thing(type);
                if (type is { TypeKind: TypeKind.Class, BaseType: { } up } && t is TypeDeclarationSyntax { BaseList: { } list } && !list.Types.Any(x => x is PrimaryConstructorBaseTypeSyntax))
                {
                    var own = type.InstanceConstructors.FirstOrDefault(k => k.IsImplicitlyDeclared && k.Parameters.Length == 0) ?? type.InstanceConstructors.FirstOrDefault(k => k.DeclaringSyntaxReferences.Any(r => r.GetSyntax() == t));
                    if (own is not null) Implied(facts.Id(own), up, t.Identifier.GetLocation());
                }
                break;
            case DelegateDeclarationSyntax or EnumMemberDeclarationSyntax:
                if (model.GetDeclaredSymbol(node) is { } one) facts.Thing(one);
                break;
            case VariableDeclaratorSyntax { Parent.Parent: BaseFieldDeclarationSyntax }:
                if (model.GetDeclaredSymbol(node) is { } field) facts.Thing(field);
                break;
            case PropertyDeclarationSyntax p when model.GetDeclaredSymbol(p) is { } property:
                if (Facts.Plain(property)) facts.Thing(property);
                else { facts.Id(property.GetMethod); facts.Id(property.SetMethod); }
                break;
            case SimpleNameSyntax name:
                Named(name);
                break;
            case LiteralExpressionSyntax { RawKind: (int)SyntaxKind.StringLiteralExpression or (int)SyntaxKind.Utf8StringLiteralExpression } s:
                facts.Say("L", From, file, N(Line(s)), Escape(s.Token.ValueText));
                break;
        }
    }

    public override void VisitTrivia(SyntaxTrivia trivia)
    {
        if (file.Length > 0 && trivia.IsKind(SyntaxKind.DisabledTextTrivia))
        {
            var s = trivia.SyntaxTree!.GetLineSpan(trivia.Span);
            facts.Say("S", file, N(s.StartLinePosition.Line + 1), N(s.EndLinePosition.Character == 0 ? s.EndLinePosition.Line : s.EndLinePosition.Line + 1));
        }
        base.VisitTrivia(trivia);
    }

    void Implied(string from, INamedTypeSymbol up, Location at)
    {
        var to = facts.Id(up.InstanceConstructors.FirstOrDefault(k => k.Parameters.All(p => p.IsOptional || p.IsParams)));
        if (from.Length > 0 && to.Length > 0) facts.Say("E", from, to, "builds", file, N(at.GetLineSpan().StartLinePosition.Line + 1), "-");
    }

    void Named(SimpleNameSyntax name)
    {
        if (name.IsPartOfStructuredTrivia()) return;
        var symbol = model.GetSymbolInfo(name).Symbol;
        if (symbol is IAliasSymbol alias) symbol = alias.Target;
        if (symbol is IMethodSymbol { MethodKind: MethodKind.Constructor } made) symbol = made.ContainingType;
        if (symbol is INamedTypeSymbol t)
        {
            var id = facts.Thing(t);
            if (id.Length > 0) facts.Say("R", From, id, "type", file, N(Line(name)));
        }
    }

    void Use(ISymbol thing, bool written, SyntaxNode at)
    {
        if (file.Length == 0) return;
        var id = facts.Thing(thing);
        if (id.Length > 0) facts.Say("R", From, id, written ? "writes" : "reads", file, N(Line(Word(at))));
    }

    void Property(IPropertySymbol p, IOperation? on, SyntaxNode at, bool read, bool written)
    {
        if (Facts.Plain(p) || p.OriginalDefinition.Locations.All(l => !l.IsInSource) && p.IsStatic && p.GetMethod is null)
        {
            if (written) Use(p, true, at);
            if (read) Use(p, false, at);
            return;
        }
        IMethodSymbol? Get(IPropertySymbol? q) { for (; q is not null; q = q.OverriddenProperty) if (q.GetMethod is { } g) return g; return null; }
        IMethodSymbol? Set(IPropertySymbol? q) { for (; q is not null; q = q.OverriddenProperty) if (q.SetMethod is { } s) return s; return null; }
        if (read && Get(p) is { } get) Edge(get, "call", at, Open(get, on));
        if (written && Set(p) is { } set) Edge(set, "call", at, Open(set, on));
        else if (written && !read && Get(p) is { ReturnsByRef: true } by) Edge(by, "call", at, Open(by, on));
    }

    void Value(IMethodSymbol m, IOperation? on, SyntaxNode at, ITypeSymbol? type)
    {
        Edge(m, "names", at);
        var id = facts.Id(m);
        if (id.Length > 0 && type is not null) facts.Say("I", id, type.ToDisplayString(SymbolDisplayFormat.CSharpErrorMessageFormat));
        if (id.Length == 0 && Open(m, on) && file.Length > 0) facts.Say("P", From, file, N(Line(Word(at))), Facts.Outside(m));
    }

    /// Both sides of an assignment: is the thing written, read, or both.
    void Target(IOperation? target)
    {
        if (target is null) return;
        _written.Add(target);
        if (target is ITupleOperation t) foreach (var e in t.Elements) Target(e);
        if (target is IDeclarationExpressionOperation d) Target(d.Expression);
        if (target is IConversionOperation c) Target(c.Operand);
    }

    void Operation(IOperation o)
    {
        var at = o.Syntax;
        var written = _written.Contains(o);
        var both = written && o.Parent is ICompoundAssignmentOperation or IIncrementOrDecrementOperation or ICoalesceAssignmentOperation;
        switch (o)
        {
            case IInvocationOperation i when i.TargetMethod.MethodKind == MethodKind.DelegateInvoke:
                if (file.Length > 0)
                {
                    var called = i.Instance is IConditionalAccessInstanceOperation ? Accessed(i) : i.Instance;
                    facts.Say("P", From, file, N(Line(Word(at))), (called?.Type ?? i.TargetMethod.ContainingType).WithNullableAnnotation(NullableAnnotation.None).ToDisplayString(SymbolDisplayFormat.CSharpErrorMessageFormat));
                    facts.Say("X", From, file, N(Line(Word(at))), Word(at) is SimpleNameSyntax w ? w.Identifier.ValueText : "Invoke");
                    if (called is IFieldReferenceOperation f) facts.Say("X", From, file, N(Line(Word(at))), f.Field.Name);
                }
                break;
            case IInvocationOperation i:
                Edge(i.TargetMethod, i.TargetMethod.MethodKind == MethodKind.Constructor ? "builds" : "call", at, i.IsVirtual && Open(i.TargetMethod, i.Instance) || (i.TargetMethod.IsStatic && i.ConstrainedToType is not null));
                break;
            case IFunctionPointerInvocationOperation p:
                if (file.Length > 0)
                {
                    facts.Say("P", From, file, N(Line(at)), p.Target.Type?.ToDisplayString(SymbolDisplayFormat.CSharpErrorMessageFormat) ?? "a pointer");
                    if (p.Syntax is InvocationExpressionSyntax { Expression: var e }) facts.Say("X", From, file, N(Line(Word(e))), Word(e) is SimpleNameSyntax s ? s.Identifier.ValueText : "pointer");
                }
                break;
            case IObjectCreationOperation n:
                Edge(n.Constructor, "builds", at);
                break;
            case IMethodReferenceOperation m:
                Value(m.Method, m.Instance, at, m.Parent is IDelegateCreationOperation or IConversionOperation ? m.Parent.Type : null);
                break;
            case IAddressOfOperation { Reference: IMethodReferenceOperation }:
                break;
            case IPropertyReferenceOperation p:
                Property(p.Property, p.Instance, at, !written || both, written);
                break;
            case IFieldReferenceOperation f:
                if (written) Use(f.Field, true, at);
                if (!written || both) Use(f.Field, false, at);
                break;
            case IEventReferenceOperation e:
                if (o.Parent is not IEventAssignmentOperation) Use(e.Event, false, at);
                break;
            case IEventAssignmentOperation { EventReference: IEventReferenceOperation e } a:
                if (e.Event.OriginalDefinition.AddMethod is { IsImplicitlyDeclared: true }) Use(e.Event, true, e.Syntax);
                else Edge(a.Adds ? e.Event.AddMethod : e.Event.RemoveMethod, "call", e.Syntax, (a.Adds ? e.Event.AddMethod : e.Event.RemoveMethod) is { } way && Open(way, e.Instance));
                break;
            case IAnonymousFunctionOperation l:
                Edge(l.Symbol, "lambda", at);
                if (l.Parent?.Type is { } kind && facts.Id(l.Symbol) is { Length: > 0 } id) facts.Say("I", id, kind.WithNullableAnnotation(NullableAnnotation.None).ToDisplayString(SymbolDisplayFormat.CSharpErrorMessageFormat));
                break;
            case ILocalFunctionOperation local:
                var inner = facts.Id(local.Symbol);
                if (inner.Length > 0) _around.Push(inner);
                foreach (var c in o.ChildOperations) Operation(c);
                if (inner.Length > 0) _around.Pop();
                return;
            case ISimpleAssignmentOperation s:
                Target(s.Target);
                break;
            case IDeconstructionAssignmentOperation d:
                Target(d.Target);
                if (at is AssignmentExpressionSyntax split) Taken(model.GetDeconstructionInfo(split), split.Right);
                break;
            case ICompoundAssignmentOperation c:
                Target(c.Target);
                Edge(c.OperatorMethod, "call", at);
                break;
            case ICoalesceAssignmentOperation c:
                Target(c.Target);
                break;
            case IIncrementOrDecrementOperation c:
                Target(c.Target);
                Edge(c.OperatorMethod, "call", at);
                break;
            case IBinaryOperation b:
                Edge(b.OperatorMethod, "call", at);
                break;
            case IUnaryOperation u:
                Edge(u.OperatorMethod, "call", at);
                break;
            case IConversionOperation c:
                Edge(c.OperatorMethod, "call", at);
                break;
            case IArgumentOperation { Parameter.RefKind: RefKind.Out } a:
                _written.Add(a.Value);
                break;
            case IForEachLoopOperation when at is CommonForEachStatementSyntax each:
                var info = model.GetForEachStatementInfo(each);
                foreach (var step in new[] { info.GetEnumeratorMethod, info.MoveNextMethod, info.CurrentProperty?.GetMethod, info.DisposeMethod })
                {
                    if (step is not null && facts.Id(step).Length > 0) Edge(step, "call", each.Expression, Open(step, null));
                }
                if (each is ForEachVariableStatementSyntax parts) Taken(model.GetDeconstructionInfo(parts), parts.Expression);
                break;
            case IAwaitOperation when at is AwaitExpressionSyntax wait:
                var how = model.GetAwaitExpressionInfo(wait);
                foreach (var step in new[] { how.GetAwaiterMethod, how.IsCompletedProperty?.GetMethod, how.GetResultMethod })
                {
                    if (step is not null && facts.Id(step).Length > 0) Edge(step, "call", wait, Open(step, null));
                }
                break;
            case IUsingOperation u:
                Ends(u.Resources, u.IsAsynchronous, at);
                break;
            case IUsingDeclarationOperation u:
                Ends(u.DeclarationGroup, u.IsAsynchronous, at);
                break;
            case IRecursivePatternOperation r:
                if (r.DeconstructSymbol is IMethodSymbol apart) Edge(apart, "call", at);
                break;
            case IDynamicInvocationOperation or IDynamicObjectCreationOperation or IDynamicIndexerAccessOperation or IInvalidOperation:
                if (file.Length > 0 && at is InvocationExpressionSyntax or ObjectCreationExpressionSyntax) facts.Say("U", From, file, N(Line(Word(at))), Word(at) is SimpleNameSyntax w2 ? w2.Identifier.ValueText : at.ToString());
                break;
            case INameOfOperation:
                // Only the name is taken: nothing in it is run or read.
                foreach (var word in at.DescendantNodes().OfType<SimpleNameSyntax>())
                {
                    var asked = model.GetSymbolInfo(word);
                    foreach (var named in (asked.Symbol is { } only ? [only] : asked.CandidateSymbols.AsEnumerable()).Concat(model.GetMemberGroup(word)))
                    {
                        if (named is IMethodSymbol m) Edge(m, "names", word);
                        else if (named is IPropertySymbol p && !Facts.Plain(p)) Edge(p.GetMethod ?? p.SetMethod, "names", word);
                        else if (named is IPropertySymbol or IFieldSymbol or IEventSymbol && file.Length > 0 && facts.Thing(named) is { Length: > 0 } thing) facts.Say("R", From, thing, "names", file, N(Line(word)));
                    }
                }
                return;
        }
        foreach (var c in o.ChildOperations) Operation(c);
    }

    static IOperation? Accessed(IOperation o)
    {
        for (var up = o.Parent; up is not null; up = up.Parent) if (up is IConditionalAccessOperation c) return c.Operation;
        return null;
    }

    void Taken(DeconstructionInfo how, SyntaxNode at)
    {
        if (how.Method is not null) Edge(how.Method, "call", at);
        foreach (var n in how.Nested) Taken(n, at);
    }

    /// What a using ends: the Dispose of the value's own type.
    void Ends(IOperation resources, bool later, SyntaxNode at)
    {
        var types = resources is IVariableDeclarationGroupOperation g ? g.Declarations.SelectMany(d => d.Declarators).Select(d => (ITypeSymbol?)d.Symbol.Type) : [resources.Type];
        foreach (var t in types.OfType<ITypeSymbol>().Distinct(SymbolEqualityComparer.Default).OfType<ITypeSymbol>())
        {
            var asked = model.Compilation.GetTypeByMetadataName(later ? "System.IAsyncDisposable" : "System.IDisposable")?.GetMembers(later ? "DisposeAsync" : "Dispose").OfType<IMethodSymbol>().FirstOrDefault();
            if (asked is null) continue;
            var has = t.TypeKind == TypeKind.Interface ? asked : t.FindImplementationForInterfaceMember(asked) as IMethodSymbol
                ?? t.GetMembers(asked.Name).OfType<IMethodSymbol>().FirstOrDefault(m => m.Parameters.Length == 0);
            if (has is null) continue;
            var open = t.TypeKind == TypeKind.Interface || (!t.IsSealed && !t.IsValueType && (has.IsVirtual || has.IsAbstract || (has.IsOverride && !has.IsSealed)));
            if (facts.Id(has).Length > 0 || open) Edge(has, "ends", at, open);
        }
    }

    /// A string on one line; what is no text (a control character, half of a pair) as \\x with its number.
    static string Escape(string s)
    {
        var b = new StringBuilder(s.Length);
        for (var i = 0; i < s.Length; i++)
        {
            var c = s[i];
            if (c == '\\') b.Append("\\\\");
            else if (c == '\t') b.Append("\\t");
            else if (c == '\n') b.Append("\\n");
            else if (c < ' ' || c == '\x7f') b.Append(CultureInfo.InvariantCulture, $"\\x{(int)c:x2}");
            else if (char.IsHighSurrogate(c) && i + 1 < s.Length && char.IsLowSurrogate(s[i + 1])) b.Append(c).Append(s[++i]);
            else if (char.IsSurrogate(c)) b.Append(CultureInfo.InvariantCulture, $"\\x{(int)c:x4}");
            else b.Append(c);
        }
        return b.ToString();
    }
}
