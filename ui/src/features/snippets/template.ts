/** `{{name}}` or `{{name:default}}`; `{{{{` is a literal `{{`. */
const TOKEN = /\{\{\{\{|\{\{([A-Za-z_][A-Za-z0-9_]*)(?::((?:(?!\}\})[^\n])*))?\}\}/g;

export type TemplateVar = { name: string; def: string | null };

/** Each variable once, in first-seen order; the first default wins. */
export function parseTemplate(body: string): { vars: readonly TemplateVar[] } {
  const vars: TemplateVar[] = [];
  for (const m of body.matchAll(TOKEN)) {
    const [, name, def] = m;
    if (name !== undefined && !vars.some((v) => v.name === name)) vars.push({ name, def: def ?? null });
  }
  return { vars };
}

/** A missing value falls back to the default, then to nothing. */
export function fillTemplate(body: string, values: Record<string, string>): string {
  const defs = new Map(parseTemplate(body).vars.map((v) => [v.name, v.def]));
  return body.replace(TOKEN, (_all, name: string | undefined) =>
    name === undefined ? "{{" : (values[name] ?? defs.get(name) ?? ""),
  );
}

/** A variable's name as a field label: `run_name` reads "Run name". */
export const varLabel = (name: string) => {
  const words = name.replace(/_+/g, " ").trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
};
