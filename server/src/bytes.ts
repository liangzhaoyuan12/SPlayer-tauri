export const BYTES_MARK = "__splayer_bytes__";

export const encodeBytesDeep = (value: any): any => {
  if (value === null || value === undefined) return value;
  if (Buffer.isBuffer(value)) {
    return { [BYTES_MARK]: value.toString("base64") };
  }
  if (value instanceof Uint8Array) {
    return { [BYTES_MARK]: Buffer.from(value).toString("base64") };
  }
  if (Array.isArray(value)) return value.map(encodeBytesDeep);
  if (typeof value === "object") {
    const out: Record<string, any> = {};
    for (const [k, v] of Object.entries(value)) out[k] = encodeBytesDeep(v);
    return out;
  }
  return value;
};

export const decodeBytesDeep = (value: any): any => {
  if (value === null || value === undefined) return value;
  if (Array.isArray(value)) return value.map(decodeBytesDeep);
  if (typeof value === "object") {
    const keys = Object.keys(value);
    if (keys.length === 1 && keys[0] === BYTES_MARK && typeof value[BYTES_MARK] === "string") {
      return Buffer.from(value[BYTES_MARK], "base64");
    }
    const out: Record<string, any> = {};
    for (const [k, v] of Object.entries(value)) out[k] = decodeBytesDeep(v);
    return out;
  }
  return value;
};
