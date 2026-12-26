// The synchronous public functions of the original, one export for each operation.

const src = "../../../../src";
const codec = await import(`${src}/rag/embeddings/embedding-cache-codec.js`);
const hashing = await import(`${src}/rag/embeddings/hash-embeddings.js`);
const chunker = await import(`${src}/rag/docs/doc-chunker.js`);
const fwReranker = await import(`${src}/rag/docs/framework-reranker.js`);
const { RAGPipeline } = await import(`${src}/rag/rag-pipeline.js`);
const { CompositeRAGPipeline } = await import(`${src}/rag/docs/composite-rag-pipeline.js`);

const PACKAGE = (p: any) => ({ name: p.name, path: p.path, version: p.version });

export function encodeCache(input: any) {
  return codec.encodeEmbeddingCache(input).toString("hex");
}

export function decodeCache(input: any) {
  return codec.decodeEmbeddingCache(Buffer.from(input.hex, "hex"));
}

export function hashEmbed(input: any) {
  const provider = new hashing.HashEmbeddingProvider(input.options);
  // `embed` awaits nothing; the values are read off the resolved promise's source.
  const tokens: number[] = [];
  const vectors = input.texts.map((text: string) => {
    const t = (provider as any).tokenize(text);
    tokens.push(t.length);
    return (provider as any).hashVector(t);
  });
  return { dimensions: provider.dimensions, embeddings: vectors, total: tokens.reduce((a, b) => a + b, 0) };
}

const stamp = (chunks: any[]) => chunks.map((c) => JSON.stringify({ ...c, indexedAt: "<t>" }));

export function chunkMarkdown(input: any) {
  return stamp(chunker.chunkMarkdown(input.content, input.path, PACKAGE(input.pkg), input.source, input.max));
}

export function chunkXml(input: any) {
  return stamp(chunker.chunkXmlDocs(input.content, input.path, PACKAGE(input.pkg)));
}

export function chunkExample(input: any) {
  return stamp(chunker.chunkCSharpExample(input.content, input.path, PACKAGE(input.pkg), input.max));
}

export function rerankFramework(input: any) {
  return fwReranker
    .rerankWithFrameworkPriority(input.query, input.hits)
    .map((r: any) => ({ id: r.chunk.id, vectorScore: r.vectorScore, finalScore: r.finalScore, matched: r.matchedKeywords }));
}

const formatted = (out: any) => ({
  text: out.text,
  included: out.included.map((r: any) => [r.chunk.id, r.chunk.content]),
  dropped: out.dropped.map((r: any) => r.chunk.id),
});

export function formatCode(input: any) {
  const pipeline = new RAGPipeline({} as any, {} as any, { useHNSW: false, contextMaxTokens: input.contextMaxTokens });
  return formatted(pipeline.formatContextWithSpans(input.results, input.budget));
}

export function formatComposite(input: any) {
  const code = new RAGPipeline({} as any, {} as any, { useHNSW: false, contextMaxTokens: input.contextMaxTokens });
  const composite = new CompositeRAGPipeline(code, {} as any, {} as any, []);
  return formatted(composite.formatContextWithSpans(input.results, input.budget));
}
