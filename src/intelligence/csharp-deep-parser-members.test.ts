/**
 * Ordinary member forms must be read as members, and an unread one must cost
 * that member only: its body's closing brace once ended the class, lost every
 * later member and threw the following types out of their namespace.
 */

import { afterEach, describe, expect, it } from "vitest";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { flattenTypes, parseDeep, type ClassDecl, type InterfaceDecl, type MemberDecl } from "./csharp-deep-parser.js";
import { CSharpFrameworkExtractor } from "./framework/framework-extractor-csharp.js";

const wrap = (member: string): string => `
namespace Orchard.Cellar
{
    public class Shelf
    {
        ${member}

        public void After() { }
    }

    public class Second { }
}`;

function shelf(member: string): { names: string[]; members: MemberDecl[] } {
  const ast = parseDeep(wrap(member), "Shelf.cs");
  expect(ast.namespaces[0]?.members.map((t) => t.name)).toEqual(["Shelf", "Second"]);
  expect(ast.types).toEqual([]);
  const members = (ast.namespaces[0]!.members[0] as ClassDecl).members;
  return { members, names: members.map((m) => (m.kind === "constructor" ? m.className : m.name)) };
}

describe("member forms of an ordinary class", () => {
  it.each([
    ["a generic method", "public T Pick<T>(int at) where T : Jar, new() { return default; }", "method", "Pick"],
    ["a generic method with two parameters", "public Dictionary<TKey, List<TValue>> Group<TKey, TValue>() { return null; }", "method", "Group"],
    ["an expression-bodied generic method", "public T First<T>() where T : class => null;", "method", "First"],
    ["an explicit interface implementation", "void ICellar.Restock() { count++; }", "method", "ICellar.Restock"],
    ["an explicit generic interface implementation", "bool IEquatable<Shelf>.Equals(Shelf other) { return true; }", "method", "IEquatable<Shelf>.Equals"],
    ["an explicit interface property", "int ICellar.Count => 3;", "property", "ICellar.Count"],
    ["a binary operator", "public static Shelf operator +(Shelf a, Shelf b) { return a; }", "method", "operator +"],
    ["an equality operator", "public static bool operator ==(Shelf a, Shelf b) => true;", "method", "operator =="],
    ["a conversion operator", "public static implicit operator int(Shelf s) { return 0; }", "method", "operator int"],
    ["a tuple return", "public (int Jars, string Label) Count() { return (1, \"a\"); }", "method", "Count"],
    ["an indexer", "public Jar this[int at] { get { return jars[at]; } set { jars[at] = value; } }", "property", "this"],
    ["an expression-bodied indexer", "public Jar this[string label] => null;", "property", "this"],
    ["a ref readonly return", "public ref readonly Jar Peek() { return ref jar; }", "method", "Peek"],
    ["an event with accessors", "public event System.Action Changed { add { x++; } remove { x--; } }", "event", "Changed"],
  ])("reads %s and everything after it", (_label, member, kind, name) => {
    const { members, names } = shelf(member);
    expect(names).toEqual([name, "After"]);
    expect(members[0]!.kind).toBe(kind);
  });

  it("measures the body of a generic method", () => {
    const { members } = shelf("public T Pick<T>(int at)\n{\n    at++;\n    at++;\n    return default;\n}");
    expect(members[0]).toMatchObject({ returnType: "T", bodyLineCount: 4, parameters: [{ name: "at", type: "int" }] });
  });

  // Not C# this parser knows; whatever it makes of the head, the body is skipped whole.
  it.each([
    ["a braced form it does not know", "public gadget Jar.! Weird { if (a) { b(); } }"],
    ["a collection initializer cut at a comma", "private Map<int, int> map = new Map<int, int> { { 1, 2 } };"],
  ])("keeps the class open over %s", (_label, member) => {
    expect(shelf(member).names.at(-1)).toBe("After");
  });

  it.each([
    ["a primary constructor", "public class Shelf(Jar jar) : Store(jar) { public void After() { } }"],
    ["a record with a body", "public record Shelf(int Jars) { public void After() { } }"],
  ])("reads %s", (_label, type) => {
    const ast = parseDeep(`namespace Orchard.Cellar { ${type} public class Second { } }`, "Shelf.cs");
    expect(ast.namespaces[0]?.members.map((t) => t.name)).toEqual(["Shelf", "Second"]);
    expect((ast.namespaces[0]!.members[0] as ClassDecl).members.map((m) => m.kind === "method" && m.name)).toEqual(["After"]);
  });

  // `in` and `out` are keywords: unread, they cost the type its members and
  // threw the types after it out of their namespace.
  it.each([
    ["a contravariant interface", "public interface ICellar<in T> { void Put(T jar); }", ["T"]],
    ["a covariant interface", "public interface ICellar<out T> where T : Jar { T Take(); }", ["T"]],
    ["two variant parameters", "public interface ICellar<in TKey, out TValue> { TValue Take(TKey key); }", ["TKey", "TValue"]],
    ["an attributed parameter", "public class Cellar<[Marker(1, 2)] T> { public void Put(T jar) { } }", ["T"]],
  ])("reads %s", (_label, type, genericParams) => {
    const ast = parseDeep(`namespace Orchard.Cellar { ${type} public class Second { } }`, "Cellar.cs");
    const members = ast.namespaces[0]!.members;
    expect(ast.types).toEqual([]);
    expect(members.map((t) => t.name)).toEqual([expect.stringMatching(/Cellar$/), "Second"]);
    expect(members[0]).toMatchObject({ genericParams, members: [expect.objectContaining({ kind: "method" })] });
  });

  it("reads an interface's generic methods", () => {
    const ast = parseDeep("public interface ICellar { T Take<T>(); void Put<T>(T jar) where T : Jar; void Plain(); }", "ICellar.cs");
    const iface = flattenTypes(ast)[0] as InterfaceDecl;
    expect(iface.members.map((m) => m.kind === "method" && m.name)).toEqual(["Take", "Put", "Plain"]);
  });
});

describe("the framework knowledge built from the parse", () => {
  let dir: string;
  afterEach(() => rmSync(dir, { recursive: true, force: true }));

  const extract = (source: string) => {
    dir = mkdtempSync(join(tmpdir(), "cs-members-"));
    writeFileSync(join(dir, "Cellar.cs"), source);
    return new CSharpFrameworkExtractor(dir, {
      name: "Orchard", packageId: "core", fileGlob: "**/*.cs", ignoreGlobs: [], sourceLanguage: "csharp",
    } as never).extract();
  };

  it("lists a variant interface's methods and the namespace of the type after it", async () => {
    const snapshot = await extract(`
namespace Orchard.Cellar
{
    public interface ISink<in T> { void Put(T jar); }
    public interface IShelf { void Plain(); }
}`);

    expect(snapshot.interfaces).toEqual([
      expect.objectContaining({ name: "ISink<T>", namespace: "Orchard.Cellar", methods: ["Put"] }),
      expect.objectContaining({ name: "IShelf", namespace: "Orchard.Cellar", methods: ["Plain"] }),
    ]);
  });

  it("lists a generic method of an interface and the namespace of the type after a generic class", async () => {
    const snapshot = await extract(`
namespace Orchard.Cellar
{
    public class Shelf { public T Pick<T>() { return default; } }
    public interface ICellar { T Take<T>(); void Plain(); }
}`);

    expect(snapshot.interfaces).toEqual([expect.objectContaining({ name: "ICellar", namespace: "Orchard.Cellar", methods: ["Take", "Plain"] })]);
  });
});
