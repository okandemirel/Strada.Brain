// Hand-written projects for `analyzer.ts`: unusual C#, asset files of odd content, and the size
// limit in UTF-16 units.
const MB = 1024 * 1024;
const asm = (...texts: string[]) => Object.fromEntries(texts.map((text, i) => [`Assets/D${String(i).padStart(2, "0")}.asmdef`, text]));
const trees: Record<string, string>[] = [
  {
    "Assets/A.cs": `namespace A.B;
[Attr] public sealed class HealthModuleConfig : Strada.Core.ModuleConfig { }
public class ModuleModule : ModuleConfig, IInitializable { }
public class Module : ModuleConfig { } public class ModuleConfig : ModuleConfig { }
public class moduleX : global::ModuleConfig { }
public abstract class AbsSystem : SystemBase { } public abstract class AbsModule : ModuleConfig { }
public class Sys1 : BurstSystemBase<Position, Velocity> { } public class Sys2 : BurstSystem<A> { } public class Sys3 : IFoo, JobSystemBase { } public class Sys4 : SystemBaseX { }
public class Sys5 : Outer.SystemBase { } public class Sys6 : BurstSystem { } public class Sys7 : List<SystemBase> { }
public partial class Sys8 : SystemBase { } public partial class Sys8 { } public partial class Sys8 : SystemBase { }
`,
    "Assets/B.cs": `namespace N1 { public class Med : EntityMediator<View<int>> { } public class Med2 : EntityMediator < V > { } public class Med3 : EntityMediator<A.B> { } public class Med4 : EntityMediator<\u00c9> { } public class Med5 : Foo, EntityMediator<V, W> { }
public class Con : Controller<M?> { } public class Con2 : Controller<M[]> { } public class Con3 : Controller<_m1> { } public class Con4 : Game.Controller<M> { } }
namespace N2 { public class Outer { public class Mid { public class Inner : SystemBase { } public struct Deep : IComponent { } } public readonly partial struct Near : IEquatable<Near>, IComponent { } public class NearSys : SystemBase { } } public struct Wrap { public struct In : IComponent { } public class C : SystemBase { } } }
`,
    "Assets/C.cs": `public class S1 : I, I1, I_, I\u00e9, I\u00c9, I\u01c5, Ia, IA, i, IIFoo<X>, IndexedNode, I\u00df { }
public struct St : IFoo<Bar<int>>, IComponent<int>, Base { } public record R(IFoo F) : Rb(F), IRec { } public interface INode : IBase { }
public class Dep : MonoBehaviour { public Dep(IFoo a, IFoo b, List<IBar> c, int d, string e = "x", params object[] f) { } public Dep(IOther o) { } [Inject] public IBaz Baz { get; set; } [Inject] IQux _a, _b; [Inject("k")] private readonly Lazy<IQuux> _q; [VContainer.Inject] void Set(ISet s) { } }
public class Dep : MonoBehaviour { }
`,
    "Assets/D.cs": "class First { }\r\nclass Second { void M() { bus.Publish<Ev>(x); bus.Subscribe<Ev>(y); a.Send<Ev>(z); b.Publish<A.B>(q); c.Publish <Sp>(q); // .Publish<Comment>\r\n d.Subscribe<\u00c9v>(q); e.Publish<G<int>>(q); f?.Publish<Q1>(q).Subscribe<Q2>(); \".Send<InText>\"; g.PublishAsync<No>(); } }\u2028h.Publish<Late>();\ri.Send<Cr>();\n.Publish<Bare>",
    "Assets/E.cs": "// no class\nbus.Publish<Ev>(1); bus.Subscribe<Other>(2);",
    "Assets/F.cs": "class Sub { void M() { bus.Subscribe<Ev>(1); bus.Subscribe<Q1>(1); } }",
    "Assets/G.cs": `class Broken : SystemBase { void M() { \n#if A\n } \n class B : ModuleConfig {`,
    "Assets/H.cs": "hex:efbbbf636c61737320426f6d203a2053797374656d42617365207b207d20636c61737320436166e9203a2053797374656d42617365207b207d",
    "Assets/__tests__/I.cs": "class constructor : SystemBase { } class __proto__ : SystemBase, IToString { }",
  },
  { ...asm(
    '{"name":0,"rootNamespace":0,"references":[0,null,true,"x",["a",["b"]],{"k":1}]}', '{"name":false,"rootNamespace":false,"references":{"0":"a","length":1}}', '{"name":["a","b"],"rootNamespace":["c"],"references":[]}', '{"name":{},"rootNamespace":{}}',
    "[]", "5", '"text"', "null", "true", "", "{}", '{"name":"dup","name":"last"}', '{"name":"a","references":["\u{1F600}","\u00e9"]}', '\ufeff{"name":"bom"}', '{"name":"c",} ', '// x\n{"name":"d"}', '{"name":"","rootNamespace":"","references":[""]}', '{"name":1e21,"rootNamespace":1.50}', '{"name":"line\\nbreak"}',
  ), "Assets/Dir.asmdef/x.txt": "", "Assets/Bytes.asmdef": "hex:7b226e616d65223a22caffe9227d" },
  {
    "Assets/P1.prefab": "m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}\nm_Script:{fileID:1,guid:0123456789abcdef0123456789abcdef}\nm_Script: {fileID: -1, guid: 1123456789abcdef0123456789abcdef}\nm_Script:\n  {fileID: 2, guid: 2123456789abcdef0123456789abcdefFF, type: 3}\nm_Script: {fileID: 3, guid: ABCDEF6789abcdef0123456789abcdef}\nm_Script: {fileID: 0}\nm_Script: { fileID: 4, guid: 3123456789abcdef0123456789abcdef }\nxm_Script: {fileID: 5,\u00a0guid: 4123456789abcdef0123456789abcdef}",
    "Assets/P.prefab.prefab": "", "Assets/.hidden.prefab": "", "Assets/Pr\u00e9 fab.prefab": "hex:ff", "Assets/Folder.prefab/Q.prefab": "",
    "Assets/S1.unity": "--- !u!1 &1\r--- !u!1 &2\u2028--- !u!1 &3\u2029--- !u!1 &4\n--- !u!1 &5 stripped\n--- !u!1 &--- !u!1 &\n --- !u!1 &6\n--- !u!114 &7\n---  !u!1 &8",
    "Assets/S2.unity": "\ufeff--- !u!1 &1", "Assets/.unity": "", "Assets/sub/node_modules/x.unity": "", "Library/L.cs": "class L { }", "Assets/Library/M.cs": "class M { }", "Assets/Temp.cs": "class T { }",
  },
  { "Assets/Exact.cs": `*${MB - 11}*class X {}//`, "Assets/Over.cs": `*${MB - 10}*class X {}//`, "Assets/OverBytes.cs": `*${MB / 2}*class X { bus.Publish<X>(); }//` },
  Object.fromEntries([...Array.from({ length: 10 }, (_, i) => [`Assets/G${i}.cs`, "->nowhere.cs"]), ...Array.from({ length: 4 }, (_, i) => [`Assets/M${i}.cs`, Array.from({ length: 7 }, (_, k) => `class C${i}${k} : Base${k}, IFoo${k} { C${i}${k}(IDep${k} d) { } }`).join("\n")])]),
  { "x.txt": "" },
];

(globalThis as any).checkTrees = trees;
await import("./analyzer.js");
