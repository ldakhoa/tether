import { McpServer } from '@modelcontextprotocol/server';
import { layout, layoutInput, layoutOutput, viewports, viewInput, viewOutput } from './layout.mjs';

const annotations = {
  readOnlyHint: true,
  destructiveHint: false,
  openWorldHint: false,
  idempotentHint: true,
};
const _meta = { securitySchemes: [{ type: 'noauth' }] };
function result(fn, output) {
  return async (input) => {
    try {
      const structuredContent = output.parse(fn(input));
      return { structuredContent, content: [{ type: 'text', text: JSON.stringify(structuredContent) }] };
    } catch (e) {
      const text =
        e instanceof RangeError
          ? e.message
          : 'Invalid layout or viewport values. Supply only the documented numeric geometry and enums.';
      return { isError: true, content: [{ type: 'text', text }] };
    }
  };
}

export function server() {
  const mcp = new McpServer({ name: 'tether-preview-layout', version: '0.1.0' });
  mcp.registerTool(
    'get_tether_viewports',
    {
      title: 'Get Tether simulator viewports',
      description:
        'Return the logical app viewport sizes in Tether Preview. For iPhone Duo, follow a sequence of whole hinge angles to determine when Tether switches displays. Returns preview coordinates, not physical hardware measurements.',
      inputSchema: viewInput,
      outputSchema: viewOutput,
      annotations,
      _meta,
    },
    result(viewports, viewOutput),
  );
  mcp.registerTool(
    'check_tether_layout',
    {
      title: 'Check Tether layout bounds',
      description:
        'Check numeric control bounds for clipping and visible overlaps on a Tether simulator. Use duo-both to compare screens with matching controls in order. Omitting coverRects tests fixed coordinates only. Optional minTarget checks both dimensions. Indices are 1-based. fitOffset is the smallest shift into the viewport, or null if resizing is required. At most 16 overlap pairs are listed. Does not read an app or run a simulator.',
      inputSchema: layoutInput,
      outputSchema: layoutOutput,
      annotations,
      _meta,
    },
    result(layout, layoutOutput),
  );
  return mcp;
}
