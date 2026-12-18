// Pure compiler queries against immutable source text. Never load project
// assemblies, analyzers, generators, build targets or response files.
using System.Text.Json;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
var query = JsonSerializer.Deserialize<Query>(Console.OpenStandardInput())!;
var proofs = new List<int>();
var inconclusive = new List<int>();
var manifest=query.Context;
var complete=manifest is { Version:1 } && !string.IsNullOrWhiteSpace(manifest.Target)
    && !string.IsNullOrWhiteSpace(manifest.Editor) && manifest.Assets.Length>0
    && manifest.Assets.All(a=>a.Hash.Length==32 && a.Hash.All(Uri.IsHexDigit) && a.Hash.Any(c=>c!='0'));
var targets=complete?new[]{manifest!.EditorAssemblies,manifest.PlayerAssemblies}:Array.Empty<Unit[]>();
var maps=targets.Select(t=>t.ToDictionary(a=>a.Name,StringComparer.Ordinal)).ToArray();
var sources=targets.Select(t=>t.SelectMany(a=>a.Sources.Select(f=>(File:f,Name:a.Name))).ToDictionary(x=>x.File,x=>x.Name,StringComparer.Ordinal)).ToArray();
var runtime = MetadataReference.CreateFromFile(typeof(object).Assembly.Location);
var release = new CSharpParseOptions(LanguageVersion.Latest);
string Owner(string file) => query.Assemblies?.GetValueOrDefault(file) ?? "MagsProbe";
var byAssembly=query.Sources.GroupBy(x=>Owner(x.Key)).ToDictionary(g=>g.Key,g=>g.ToArray());
// Compile immutable sources by the actual .asmdef graph, with references
// resolved from local GUID metadata. Never evaluate an untrusted build.
var configs=new Dictionary<(string,string),CSharpCompilation>();
CSharpCompilation Compile(string name,CSharpParseOptions options,HashSet<string> stack,int target) {
    Unit? unit=target<0?null:maps[target].GetValueOrDefault(name);
    if(target>=0 && unit==null)throw new InvalidDataException("Unknown target assembly");
    if(unit!=null)options=release.WithPreprocessorSymbols(unit.Defines);
    var key=(name,target+":"+string.Join(",",options.PreprocessorSymbolNames));
    if(configs.TryGetValue(key,out var previous))return previous;
    if(stack.Count>=128 || !stack.Add(name))throw new InvalidDataException("Cyclic assembly graph");
    var references=new List<MetadataReference>{runtime};
    foreach(var dep in unit?.References??query.References?.GetValueOrDefault(name)??Array.Empty<string>()){
        if(byAssembly.ContainsKey(dep) && (target<0 || maps[target].ContainsKey(dep)))
            references.Add(Compile(dep,options,stack,target).ToMetadataReference());
    }
    stack.Remove(name);
    var trees=byAssembly[name].Where(pair=>target<0 || sources[target].GetValueOrDefault(pair.Key)==name)
        .Select(pair=>CSharpSyntaxTree.ParseText(pair.Value,options,pair.Key));
    return configs[key]=CSharpCompilation.Create(name,trees,references,
        new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary,concurrentBuild:false));
}
foreach (var batch in query.Findings.Select((f,i)=>(f,i)).GroupBy(x=>x.f.File)) {
    if (!query.Sources.TryGetValue(batch.Key, out var source)) continue;
    var good = batch.Select(x=>x.i).ToHashSet();
    var seen = new HashSet<int>();
    // Consider all combinations of local conditional symbols, even when
    // the current Editor has selected only one target. Refuse oversized cases.
    var symbols=CSharpSyntaxTree.ParseText(source).GetRoot().DescendantTrivia(descendIntoTrivia:true)
        .Select(x=>x.GetStructure()).OfType<ConditionalDirectiveTriviaSyntax>()
        .SelectMany(x=>x.Condition.DescendantNodesAndSelf().OfType<IdentifierNameSyntax>())
        .Select(x=>x.Identifier.ValueText).Append("UNITY_EDITOR").Distinct().Take(5).ToArray();
    var variants=new List<(int Target,CSharpParseOptions Options)>();
    if(symbols.Length<=4)
        for(int mask=0;mask<(1<<symbols.Length);mask++)
            variants.Add((-1,release.WithPreprocessorSymbols(symbols.Where((_,i)=>(mask&(1<<i))!=0))));
    if(complete && sources.All(m=>m.GetValueOrDefault(batch.Key)==Owner(batch.Key))
        && manifest!.Assets.Any(a=>a.Path==batch.Key)) {
        for(int t=0;t<targets.Length;t++) variants.Add((t,release));
    } else if(symbols.Length>4 || manifest!=null) {
        inconclusive.AddRange(good);continue;
    }
    foreach(var (target,opt) in variants) {
        var compilation=Compile(Owner(batch.Key),opt,new(),target);
        var tree=compilation.SyntaxTrees.Single(t=>t.FilePath==batch.Key);
        if(tree.GetDiagnostics().Any(d=>d.Severity==DiagnosticSeverity.Error)){good.Clear();break;}
        var model=compilation.GetSemanticModel(tree);
        var tokens=tree.GetRoot().DescendantTokens().Where(t=>t.IsKind(SyntaxKind.IdentifierToken)).ToLookup(t=>t.ValueText);
        foreach(var (f,index) in batch) {
            foreach(var token in tokens[f.Symbol]) {
                var node=token.Parent;
                if (token.GetLocation().GetLineSpan().StartLinePosition.Line+1!=f.Line)continue;
                seen.Add(index);
                if(node is not IdentifierNameSyntax use || model.GetAliasInfo(use)!=null){good.Remove(index);break;}
                var info=model.GetSymbolInfo(use);
                var s=info.Symbol;
                // Positive evidence only. Unbound, inherited, imported and
                // alternative type references keep the original gate.
                if (s is not (ILocalSymbol or IParameterSymbol or IPropertySymbol or IFieldSymbol) ||
                    info.CandidateReason!=CandidateReason.None || s.DeclaringSyntaxReferences.Length!=1 ||
                    s.DeclaringSyntaxReferences[0].SyntaxTree!=tree ||
                    !SymbolEqualityComparer.Default.Equals(s.ContainingType,model.GetEnclosingSymbol(use.SpanStart)?.ContainingType)){
                    good.Remove(index);break;
                }
            }
        }
    }
    proofs.AddRange(good.Where(seen.Contains));
    inconclusive.AddRange(good.Where(i=>!seen.Contains(i)));
}
if(query.Detailed)Console.WriteLine(JsonSerializer.Serialize(new { Verified=proofs, Inconclusive=inconclusive }));
else Console.WriteLine(JsonSerializer.Serialize(proofs));
record Unit(string Name,string[] Sources,string[] Defines,string[] References,string[] Compiled);
record Asset(string Path,string Hash);
record CompilerGraph(int Version,string Target,string Editor,Unit[] EditorAssemblies,Unit[] PlayerAssemblies,Asset[] Assets);
record Query(Dictionary<string,string> Sources, Finding[] Findings,
    Dictionary<string,string>? Assemblies=null, Dictionary<string,string[]>? References=null, CompilerGraph? Context=null, bool Detailed=false);
record Finding(string File,int Line,string Symbol);
