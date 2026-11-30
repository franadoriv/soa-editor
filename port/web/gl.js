// The rasterizer on the graphics card, for the web: port/host/gfx_gl.c's native renderer in WebGL2.
//
// The game module does everything up to the triangle (the command stream, the registers, transform and
// lighting) and sends what gfx_gl.c sends its native host: the prepared state (GfxGlState), batches of
// clip-space vertices (GfxVertex), and the frame buffer's clears, read-backs and presents. Here, as there,
// a fragment shader is generated for each texture environment, with the combiner in integer arithmetic,
// and the frame buffer is an object the size of the console's, used upside down: its row 0 is the top row
// of the picture, so that scissor boxes, copies and read-backs use the console's coordinates unchanged.
//
// What WebGL2 lacks of the native renderer:
// - logic operations, which the game needs (its shadow volumes count in one colour channel with AND and
//   OR). They are done in the fragment shader instead, on a copy of the frame buffer taken before the
//   draw; right as long as the triangles of one draw do not overlap, which holds for the game's (full
//   screen rectangles);
// - early fragment tests (the depth test of a texture environment that discards runs after the discard).

const EFB_WIDTH = 640, EFB_HEIGHT = 528;
const VERTEX_BYTES = 144; // GfxVertex: x y z w, two colours of four floats, eight coordinates of three
// GfxGlState, by offset (port/host/gfx.h; the numbers are checked by the layout the module was built with)
const STATE = {
  stage_count: 0, cull: 4, stage: 8, coord_scale: 520, left: 588, top: 592, right: 596, bottom: 600,
  offset_x: 604, offset_y: 608, depth_test: 612, depth_function: 616, depth_write: 620, depth_early: 624,
  blend: 628, subtract: 632, color_write: 636, alpha_write: 640, source_factor: 644, dest_factor: 648,
  logic: 652, frame_has_alpha: 664, compare0: 668, compare1: 672, reference0: 676, reference1: 680,
  compare_logic: 684, fog_type: 688, fog_shift: 692, fog_color: 696, fog_orthographic: 708, fog_a: 712,
  fog_c: 716, fog_magnitude: 720, tev_register: 728, tev_konst: 792, viewport: 856, texture: 880,
};
const STAGE_BYTES = 32, TEXTURE_BYTES = 28;

const VERTEX_SHADER = `#version 300 es
in vec4 a_position; in vec4 a_color0; in vec4 a_color1;
in vec3 a_tex0; in vec3 a_tex1; in vec3 a_tex2; in vec3 a_tex3;
in vec3 a_tex4; in vec3 a_tex5; in vec3 a_tex6; in vec3 a_tex7;
uniform vec3 u_view_scale; uniform vec3 u_view_offset;
out vec4 v_color0; out vec4 v_color1;
out vec3 v_tex0; out vec3 v_tex1; out vec3 v_tex2; out vec3 v_tex3;
out vec3 v_tex4; out vec3 v_tex5; out vec3 v_tex6; out vec3 v_tex7;
void main() {
    // The console's viewport to pixels of the 640x528 frame buffer, then to clip space over that whole
    // buffer; depth 0..2^24 to -1..1. Everything times w.
    float w = a_position.w;
    vec3 p = u_view_scale * a_position.xyz + u_view_offset * w;
    gl_Position = vec4(p.x / 320.0 - w, p.y / 264.0 - w, p.z / 8388608.0 - w, w);
    v_color0 = a_color0; v_color1 = a_color1;
    v_tex0 = a_tex0; v_tex1 = a_tex1; v_tex2 = a_tex2; v_tex3 = a_tex3;
    v_tex4 = a_tex4; v_tex5 = a_tex5; v_tex6 = a_tex6; v_tex7 = a_tex7;
}
`;

const COLOR_INPUT = ['prev.rgb', 'prev.aaa', 'c0.rgb', 'c0.aaa', 'c1.rgb', 'c1.aaa', 'c2.rgb', 'c2.aaa',
  'tex.rgb', 'tex.aaa', 'ras.rgb', 'ras.aaa', 'ivec3(255)', 'ivec3(128)', 'konst.rgb', 'ivec3(0)'];
const ALPHA_INPUT = ['prev.a', 'c0.a', 'c1.a', 'c2.a', 'tex.a', 'ras.a', 'konst.a', '0'];
const REGISTER = ['prev', 'c0', 'c1', 'c2'];
const BIAS = ['0', '128', '-128'];
const ALPHA_TEST = ['false', 'alpha < R', 'alpha == R', 'alpha <= R', 'alpha > R', 'alpha != R', 'alpha >= R', 'true'];
const LOGIC = ['&&', '||', '!=', '=='];
const FRACTION = [255, 223, 191, 159, 128, 96, 64, 32];
// The logic operations that read the frame buffer, of source and destination (gfx_raster.c's logic_of);
// the others are a constant, the source or the destination, and need no copy of it.
const LOGIC_OPERATION = { 1: 'src & dst', 2: 'src & ~dst', 4: '~src & dst', 6: 'src ^ dst', 7: 'src | dst', 8: '~(src | dst)',
  9: '~(src ^ dst)', 10: '~dst', 11: 'src | ~dst', 13: '~src | dst', 14: '~(src & dst)' };
const LOGIC_CONSTANT = { 0: 'ivec4(0)', 12: '~src', 15: 'ivec4(255)' };
const BEHIND_UNIT = 8, DEPTH_UNIT = 9; // the texture units of the frame buffer's copy and of its depth

const swizzle = (table) => [...table].map((k) => 'rgba'[k & 3]).join('');

/// A stage of the texture environment, read from the state.
function readStage(bytes, at) {
  const b = bytes.subarray(at, at + STAGE_BYTES);
  return {
    color_in: b.subarray(0, 4), alpha_in: b.subarray(4, 8),
    color_bias: b[8], color_op: b[9], color_clamp: b[10], color_scale: b[11], color_dest: b[12],
    alpha_bias: b[13], alpha_op: b[14], alpha_clamp: b[15], alpha_scale: b[16], alpha_dest: b[17],
    ras_swap: b.subarray(18, 22), tex_swap: b.subarray(22, 26),
    tex_enable: b[26], tex_map: b[27], tex_coord: b[28], ras_channel: b[29], konst_color: b[30], konst_alpha: b[31],
  };
}

function konstant(stage) {
  const c = stage.konst_color, a = stage.konst_alpha;
  let text = '    konst = ivec4(';
  if (c < 8) text += `ivec3(${FRACTION[c]})`;
  else if (c < 12) text += 'ivec3(0)';
  else if (c < 16) text += `u_konst[${c - 12}].rgb`;
  else text += `ivec3(u_konst[${c & 3}][${(c - 16) >> 2}])`;
  if (a < 8) text += `, ${FRACTION[a]});\n`;
  else if (a < 16) text += ', 0);\n';
  else text += `, u_konst[${a & 3}][${(a - 16) >> 2}]);\n`;
  return text;
}

/// The fragment shader of a texture environment: gfx_raster.c's environment(), as text.
function fragmentShader(env) {
  let s = `#version 300 es
precision highp float; precision highp int; precision highp sampler2D;
uniform ivec4 u_reg[4]; uniform ivec4 u_konst[4]; uniform ivec2 u_alpha_ref;
uniform sampler2D u_tex[8]; uniform vec2 u_scale[16];
uniform vec4 u_fog; uniform vec3 u_fog_color; uniform sampler2D u_behind;
in vec4 v_color0; in vec4 v_color1;
in vec3 v_tex0; in vec3 v_tex1; in vec3 v_tex2; in vec3 v_tex3;
in vec3 v_tex4; in vec3 v_tex5; in vec3 v_tex6; in vec3 v_tex7;
out vec4 o_color;
void main() {
    ivec4 prev = u_reg[0], c0 = u_reg[1], c1 = u_reg[2], c2 = u_reg[3], tex, ras, konst;
    ivec3 a, b, c, d, mixed, rgb; int aa, ab, ac, ad, alpha; bool pass;
`;
  env.stages.forEach((stage, i) => {
    s += `    /* stage ${i} */\n`;
    if (stage.tex_enable) {
      const t = `v_tex${stage.tex_coord}`;
      s += `    tex = ivec4(texture(u_tex[${stage.tex_map}], ${t}.xy / (${t}.z != 0.0 ? ${t}.z : 1.0) * u_scale[${i}]) * 255.0 + 0.5).${swizzle(stage.tex_swap)};\n`;
    } else {
      s += '    tex = ivec4(255);\n';
    }
    if (stage.ras_channel < 2) s += `    ras = ivec4(clamp(v_color${stage.ras_channel}, 0.0, 255.0) + 0.5).${swizzle(stage.ras_swap)};\n`;
    else s += '    ras = ivec4(0);\n';
    s += konstant(stage);
    s += `    a = ${COLOR_INPUT[stage.color_in[0]]} & 255; b = ${COLOR_INPUT[stage.color_in[1]]} & 255; c = ${COLOR_INPUT[stage.color_in[2]]} & 255; d = ${COLOR_INPUT[stage.color_in[3]]};\n`;
    s += `    aa = ${ALPHA_INPUT[stage.alpha_in[0]]}; ab = ${ALPHA_INPUT[stage.alpha_in[1]]}; ac = ${ALPHA_INPUT[stage.alpha_in[2]]}; ad = ${ALPHA_INPUT[stage.alpha_in[3]]};\n`;
    if (stage.color_bias !== 3) {
      s += '    c += c >> 7; mixed = a * (256 - c) + b * c;\n';
      s += `    rgb = (d + ${BIAS[stage.color_bias]}) * 256 ${stage.color_op ? '-' : '+'} mixed;\n`;
      if (stage.color_scale === 1) s += '    rgb *= 2;\n';
      else if (stage.color_scale === 2) s += '    rgb *= 4;\n';
      else if (stage.color_scale === 3) s += '    rgb /= 2;\n';
      s += '    rgb = (rgb + 128) >> 8;\n';
    } else { // compare a and b; the scale field says what, the op field how
      const op = stage.color_op ? '==' : '>';
      if (stage.color_scale === 3) {
        s += `    rgb = d + ivec3(${stage.color_op ? 'equal' : 'greaterThan'}(a, b)) * c;\n`;
      } else {
        if (stage.color_scale === 0) s += `    pass = a.r ${op} b.r;\n`;
        else if (stage.color_scale === 1) s += `    pass = (a.g << 8 | a.r) ${op} (b.g << 8 | b.r);\n`;
        else s += `    pass = (a.b << 16 | a.g << 8 | a.r) ${op} (b.b << 16 | b.g << 8 | b.r);\n`;
        s += '    rgb = d + (pass ? c : ivec3(0));\n';
      }
    }
    s += `    rgb = clamp(rgb, ${stage.color_clamp ? '0, 255' : '-1024, 1023'});\n`;
    if (stage.alpha_bias !== 3) {
      s += '    aa &= 255; ab &= 255; ac &= 255; ac += ac >> 7;\n';
      s += `    alpha = (ad + ${BIAS[stage.alpha_bias]}) * 256 ${stage.alpha_op ? '-' : '+'} (aa * (256 - ac) + ab * ac);\n`;
      if (stage.alpha_scale === 1) s += '    alpha *= 2;\n';
      else if (stage.alpha_scale === 2) s += '    alpha *= 4;\n';
      else if (stage.alpha_scale === 3) s += '    alpha /= 2;\n';
      s += '    alpha = (alpha + 128) >> 8;\n';
    } else {
      const op = stage.alpha_op ? '==' : '>';
      if (stage.alpha_scale === 3) s += `    pass = (aa & 255) ${op} (ab & 255);\n`;
      else if (stage.alpha_scale === 0) s += `    pass = a.r ${op} b.r;\n`;
      else if (stage.alpha_scale === 1) s += `    pass = (a.g << 8 | a.r) ${op} (b.g << 8 | b.r);\n`;
      else s += `    pass = (a.b << 16 | a.g << 8 | a.r) ${op} (b.b << 16 | b.g << 8 | b.r);\n`;
      s += '    alpha = ad + (pass ? ac & 255 : 0);\n';
    }
    s += `    alpha = clamp(alpha, ${stage.alpha_clamp ? '0, 255' : '-1024, 1023'});\n`;
    s += `    ${REGISTER[stage.color_dest]}.rgb = rgb; ${REGISTER[stage.alpha_dest]}.a = alpha;\n`;
  });
  const last = env.stages[env.stages.length - 1];
  s += `    rgb = ${REGISTER[last.color_dest]}.rgb & 255; alpha = ${REGISTER[last.alpha_dest]}.a & 255;\n`;
  const first = ALPHA_TEST[env.compare0].replace('R', 'u_alpha_ref.x'), second = ALPHA_TEST[env.compare1].replace('R', 'u_alpha_ref.y');
  s += `    if (!((${first}) ${LOGIC[env.compare_logic]} (${second}))) discard;\n`;
  if (env.fog_type) {
    s += '    float depth = gl_FragCoord.z * 16777215.0, e;\n';
    if (env.fog_orthographic) s += '    e = u_fog.x * depth / 16777216.0;\n';
    else s += '    e = u_fog.z - floor(depth / u_fog.w); e = e != 0.0 ? u_fog.x * 16777216.0 / e : 1.0e9;\n';
    s += '    e = clamp(e - u_fog.y, 0.0, 1.0);\n';
    if (env.fog_type === 4) s += '    e = 1.0 - exp2(-8.0 * e);\n';
    else if (env.fog_type === 5) s += '    e = 1.0 - exp2(-8.0 * e * e);\n';
    else if (env.fog_type === 6) s += '    e = exp2(-8.0 * (1.0 - e));\n';
    else if (env.fog_type === 7) s += '    e = exp2(-8.0 * (1.0 - e) * (1.0 - e));\n';
    s += '    int fog = int(e * 256.0); rgb = (rgb * (256 - fog) + ivec3(u_fog_color) * fog) >> 8;\n';
  }
  const logic = LOGIC_OPERATION[env.logic] ?? LOGIC_CONSTANT[env.logic];
  if (logic) { // on the frame buffer's 8-bit channels, as gfx_raster.c does it
    s += '    ivec4 src = ivec4(rgb, alpha), dst = ivec4(texelFetch(u_behind, ivec2(gl_FragCoord.xy), 0) * 255.0 + 0.5);\n';
    s += `    src = (${logic}) & 255; rgb = src.rgb; alpha = src.a;\n`;
  }
  return s + '    o_color = vec4(rgb, alpha) / 255.0;\n}\n';
}

// Depth read back as colour: WebGL2 cannot read a depth buffer, so its texture is drawn into bytes.
const DEPTH_VERTEX = `#version 300 es
void main() {
    vec2 p = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 4.0 - 1.0;
    gl_Position = vec4(p, 0.0, 1.0);
}
`;
const DEPTH_FRAGMENT = `#version 300 es
precision highp float; precision highp int; precision highp sampler2D;
uniform sampler2D u_depth;
out vec4 o_color;
void main() {
    uint depth = uint(texelFetch(u_depth, ivec2(gl_FragCoord.xy), 0).r * 16777215.0 + 0.5);
    o_color = vec4(float(depth & 255u), float(depth >> 8 & 255u), float(depth >> 16 & 255u), 255.0) / 255.0;
}
`;

/// Start the renderer on `canvas`. `host.memory` is the module's memory, `host.log` prints a line.
export function start(canvas, host, options = {}) {
  canvas.width = options.width ?? 1280;
  canvas.height = options.height ?? 960;
  const gl = canvas.getContext('webgl2', { alpha: false, antialias: false, depth: false, stencil: false, preserveDrawingBuffer: options.preserve ?? true });
  if (!gl) throw new Error('this browser has no WebGL2');
  const bytes = () => new Uint8Array(host.memory.buffer);
  const view = () => new DataView(host.memory.buffer);

  function compile(kind, text) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, text);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(`GL: a shader does not compile: ${gl.getShaderInfoLog(shader)}\n${text}`);
    return shader;
  }
  function link(vertex, fragment, attributes = []) {
    const program = gl.createProgram();
    gl.attachShader(program, vertex);
    gl.attachShader(program, fragment);
    attributes.forEach((name, index) => gl.bindAttribLocation(program, index, name));
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(`GL: a program does not link: ${gl.getProgramInfoLog(program)}`);
    return program;
  }

  // The frame buffer the game draws in (multisampled when the card allows), and the plain one its copies,
  // read-backs and the picture shown are resolved into; that one's depth is a texture, to be read as colour.
  const target = (color, depth) => {
    const buffer = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, buffer);
    color(), depth();
    if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) throw new Error('GL: the browser refuses the frame buffer');
    return buffer;
  };
  const plainColor = gl.createTexture(), plainDepth = gl.createTexture();
  const plain = target(() => {
    gl.bindTexture(gl.TEXTURE_2D, plainColor);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, EFB_WIDTH, EFB_HEIGHT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, plainColor, 0);
  }, () => {
    gl.bindTexture(gl.TEXTURE_2D, plainDepth);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT24, EFB_WIDTH, EFB_HEIGHT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, plainDepth, 0);
  });
  const samples = Math.min(options.samples ?? 4, gl.getParameter(gl.MAX_SAMPLES));
  let frame = plain;
  if (samples >= 2) {
    const renderbuffer = (format, attachment) => () => {
      const buffer = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, buffer);
      gl.renderbufferStorageMultisample(gl.RENDERBUFFER, samples, format, EFB_WIDTH, EFB_HEIGHT);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, attachment, gl.RENDERBUFFER, buffer);
    };
    frame = target(renderbuffer(gl.RGBA8, gl.COLOR_ATTACHMENT0), renderbuffer(gl.DEPTH_COMPONENT24, gl.DEPTH_ATTACHMENT));
  }
  const depthBytes = target(() => {
    const texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, EFB_WIDTH, EFB_HEIGHT);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
  }, () => {});
  // The frame buffer as it is behind a draw with a logic operation, for its shader to read.
  const behindColor = gl.createTexture();
  const behind = target(() => {
    gl.bindTexture(gl.TEXTURE_2D, behindColor);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, EFB_WIDTH, EFB_HEIGHT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, behindColor, 0);
  }, () => {});
  const depthProgram = link(compile(gl.VERTEX_SHADER, DEPTH_VERTEX), compile(gl.FRAGMENT_SHADER, DEPTH_FRAGMENT));
  gl.useProgram(depthProgram);
  gl.uniform1i(gl.getUniformLocation(depthProgram, 'u_depth'), DEPTH_UNIT);
  // both stay bound to units of their own, which the game's textures never use
  gl.activeTexture(gl.TEXTURE0 + BEHIND_UNIT);
  gl.bindTexture(gl.TEXTURE_2D, behindColor);
  gl.activeTexture(gl.TEXTURE0 + DEPTH_UNIT);
  gl.bindTexture(gl.TEXTURE_2D, plainDepth);
  gl.activeTexture(gl.TEXTURE0);
  const emptyArray = gl.createVertexArray();

  const vertexShader = compile(gl.VERTEX_SHADER, VERTEX_SHADER);
  const vertexArray = gl.createVertexArray(), vertexBuffer = gl.createBuffer();
  gl.bindVertexArray(vertexArray);
  gl.bindBuffer(gl.ARRAY_BUFFER, vertexBuffer);
  for (let i = 0; i < 11; i++) gl.enableVertexAttribArray(i);
  gl.vertexAttribPointer(0, 4, gl.FLOAT, false, VERTEX_BYTES, 0);
  gl.vertexAttribPointer(1, 4, gl.FLOAT, false, VERTEX_BYTES, 16);
  gl.vertexAttribPointer(2, 4, gl.FLOAT, false, VERTEX_BYTES, 32);
  for (let i = 0; i < 8; i++) gl.vertexAttribPointer(3 + i, 3, gl.FLOAT, false, VERTEX_BYTES, 48 + 12 * i);
  const ATTRIBUTES = ['a_position', 'a_color0', 'a_color1', ...Array.from({ length: 8 }, (_, i) => `a_tex${i}`)];

  gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
  gl.viewport(0, 0, EFB_WIDTH, EFB_HEIGHT);
  gl.disable(gl.DITHER);
  gl.clearColor(0, 0, 0, 1);
  gl.clearDepth(1);
  gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
  gl.pixelStorei(gl.PACK_ALIGNMENT, 1);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  const info = gl.getExtension('WEBGL_debug_renderer_info');
  host.log(`[web] drawing with WebGL2: ${info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER)}${samples >= 2 ? `, ${samples}x MSAA` : ''}`);

  const programs = new Map();
  const textures = [null]; // by the name the module keeps for each decoded texture; 0 is none
  const versions = [0];
  let reads = null; // the box of the frame buffer the current state's logic operation reads, or null
  let current = null, mask = [true, true, true, true]; // the program and colour mask of the last state
  const counts = { states: 0, draws: 0, vertices: 0, reads: 0, presents: 0, programs: 0, copies: 0 };

  function programFor(env, key) {
    let program = programs.get(key);
    if (!program) {
      const name = link(vertexShader, compile(gl.FRAGMENT_SHADER, fragmentShader(env)), ATTRIBUTES);
      gl.useProgram(name);
      program = { name };
      for (const uniform of ['u_reg', 'u_konst', 'u_alpha_ref', 'u_scale', 'u_fog', 'u_fog_color', 'u_view_scale', 'u_view_offset']) {
        program[uniform] = gl.getUniformLocation(name, uniform);
      }
      gl.uniform1iv(gl.getUniformLocation(name, 'u_tex'), [0, 1, 2, 3, 4, 5, 6, 7]);
      gl.uniform1i(gl.getUniformLocation(name, 'u_behind'), BEHIND_UNIT);
      programs.set(key, program);
      counts.programs++;
    }
    return program;
  }

  const WRAP = [gl.CLAMP_TO_EDGE, gl.REPEAT, gl.MIRRORED_REPEAT, gl.REPEAT];
  const DEPTH_FUNCTION = [gl.NEVER, gl.LESS, gl.EQUAL, gl.LEQUAL, gl.GREATER, gl.NOTEQUAL, gl.GEQUAL, gl.ALWAYS];
  const blendFactor = (which, sourceSide) => [gl.ZERO, gl.ONE, sourceSide ? gl.DST_COLOR : gl.SRC_COLOR,
    sourceSide ? gl.ONE_MINUS_DST_COLOR : gl.ONE_MINUS_SRC_COLOR, gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.DST_ALPHA, gl.ONE_MINUS_DST_ALPHA][which & 7];

  /// Resolve a rectangle of the multisampled buffer into the plain one.
  function resolve(left, top, width, height, mask) {
    if (frame === plain) return;
    const scissor = gl.isEnabled(gl.SCISSOR_TEST);
    gl.disable(gl.SCISSOR_TEST);
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, frame);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, plain);
    gl.blitFramebuffer(left, top, left + width, top + height, left, top, left + width, top + height, mask, gl.NEAREST);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, frame);
    if (scissor) gl.enable(gl.SCISSOR_TEST);
  }

  return {
    counts,
    /// The state of the registers, given to GL: gfx_gl_apply with the module's GfxGlState.
    state(address) {
      const memory = bytes(), data = view();
      const int = (offset) => data.getInt32(address + offset, true);
      const float = (offset) => data.getFloat32(address + offset, true);
      counts.states++;
      const stageCount = int(STATE.stage_count);
      const bound = [];
      for (let i = 0; i < 8; i++) bound.push(data.getUint32(address + STATE.texture + i * TEXTURE_BYTES, true) !== 0);
      const stages = [];
      // A logic operation takes blending's place on the console; "copy" is plain drawing.
      const logic = int(STATE.logic) === 3 ? -1 : int(STATE.logic);
      let key = `${stageCount},${int(STATE.compare0)},${int(STATE.compare1)},${int(STATE.compare_logic)},${int(STATE.fog_type)},${int(STATE.fog_orthographic)},${logic}`;
      for (let i = 0; i < stageCount; i++) {
        const stage = readStage(memory, address + STATE.stage + i * STAGE_BYTES);
        if (!stage.tex_enable || !bound[stage.tex_map & 7]) stage.tex_enable = 0;
        stages.push(stage);
        const raw = memory.subarray(address + STATE.stage + i * STAGE_BYTES, address + STATE.stage + (i + 1) * STAGE_BYTES);
        key += `|${stage.tex_enable}:${Array.prototype.join.call(raw, '.')}`;
      }
      const program = programFor({ stages, compare0: int(STATE.compare0), compare1: int(STATE.compare1), compare_logic: int(STATE.compare_logic),
        fog_type: int(STATE.fog_type), fog_orthographic: int(STATE.fog_orthographic), logic }, key);
      gl.useProgram((current = program.name));
      gl.uniform4iv(program.u_reg, new Int32Array(host.memory.buffer, address + STATE.tev_register, 16));
      gl.uniform4iv(program.u_konst, new Int32Array(host.memory.buffer, address + STATE.tev_konst, 16));
      gl.uniform2i(program.u_alpha_ref, int(STATE.reference0), int(STATE.reference1));
      gl.uniform3f(program.u_view_scale, float(STATE.viewport), float(STATE.viewport + 4), float(STATE.viewport + 8));
      gl.uniform3f(program.u_view_offset, float(STATE.viewport + 12) - int(STATE.offset_x), float(STATE.viewport + 16) - int(STATE.offset_y), float(STATE.viewport + 20));
      gl.uniform4f(program.u_fog, float(STATE.fog_a), float(STATE.fog_c), data.getUint32(address + STATE.fog_magnitude, true), 2 ** int(STATE.fog_shift));
      gl.uniform3f(program.u_fog_color, int(STATE.fog_color), int(STATE.fog_color + 4), int(STATE.fog_color + 8));

      // textures: one GL texture per decoded texture, sent again when the module decoded it again
      const scale = new Float32Array(32);
      const named = new Map(); // pixels address -> name, for a texture bound to two maps in this state
      stages.forEach((stage, i) => {
        if (!stage.tex_enable) return;
        const at = address + STATE.texture + (stage.tex_map & 7) * TEXTURE_BYTES;
        const pixels = data.getUint32(at, true), width = data.getUint32(at + 4, true), height = data.getUint32(at + 8, true);
        const version = data.getUint32(at + 12, true);
        let name = data.getUint32(at + 16, true) || named.get(pixels) || 0;
        if (!name) {
          name = textures.push(gl.createTexture()) - 1;
          versions[name] = ~version >>> 0;
        }
        named.set(pixels, name);
        gl.activeTexture(gl.TEXTURE0 + (stage.tex_map & 7));
        gl.bindTexture(gl.TEXTURE_2D, textures[name]);
        if (versions[name] !== version) {
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, memory, pixels);
          versions[name] = version;
        }
        const linear = memory[at + 26] ? gl.LINEAR : gl.NEAREST;
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, WRAP[memory[at + 24] & 3]);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, WRAP[memory[at + 25] & 3]);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, linear);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, linear);
        scale[2 * i] = float(STATE.coord_scale + 8 * stage.tex_coord) / width;
        scale[2 * i + 1] = float(STATE.coord_scale + 8 * stage.tex_coord + 4) / height;
        data.setUint32(at + 16, name, true);
        data.setUint32(at + 20, version, true);
      });
      gl.uniform2fv(program.u_scale, scale);

      if (int(STATE.subtract)) {
        gl.enable(gl.BLEND);
        gl.blendEquation(gl.FUNC_REVERSE_SUBTRACT);
        gl.blendFunc(gl.ONE, gl.ONE);
      } else if (int(STATE.blend)) {
        gl.enable(gl.BLEND);
        gl.blendEquation(gl.FUNC_ADD);
        gl.blendFunc(blendFactor(int(STATE.source_factor), true), blendFactor(int(STATE.dest_factor), false));
      } else {
        gl.disable(gl.BLEND);
      }
      const colorWrite = int(STATE.color_write) !== 0 && logic !== 5; // "no operation" keeps what is there
      if (int(STATE.depth_test)) {
        gl.enable(gl.DEPTH_TEST);
        gl.depthFunc(DEPTH_FUNCTION[int(STATE.depth_function) & 7]);
        gl.depthMask(int(STATE.depth_write) !== 0);
      } else {
        gl.disable(gl.DEPTH_TEST); // and no depth is written, as on the console
      }
      // A frame buffer without alpha reads as opaque: keep its alpha at one.
      mask = [colorWrite, colorWrite, colorWrite, int(STATE.alpha_write) !== 0 && int(STATE.frame_has_alpha) !== 0];
      gl.colorMask(...mask);
      const cull = int(STATE.cull);
      if (cull === 0) {
        gl.disable(gl.CULL_FACE);
      } else { // a front face is clockwise on the screen, which this upside-down buffer sees as CCW
        gl.enable(gl.CULL_FACE);
        gl.frontFace(gl.CCW);
        gl.cullFace(cull === 1 ? gl.BACK : cull === 2 ? gl.FRONT : gl.FRONT_AND_BACK);
      }
      const left = int(STATE.left), top = int(STATE.top);
      gl.enable(gl.SCISSOR_TEST);
      const width = Math.max(0, int(STATE.right) - left), height = Math.max(0, int(STATE.bottom) - top);
      gl.scissor(left, top, width, height);
      reads = logic in LOGIC_OPERATION && colorWrite ? [left, top, left + width, top + height] : null;
    },

    draw(vertices, count) {
      counts.draws++;
      counts.vertices += count;
      if (reads) { // the frame buffer as it is now, where this draw's shader reads it
        counts.copies++;
        gl.disable(gl.SCISSOR_TEST);
        gl.bindFramebuffer(gl.READ_FRAMEBUFFER, frame);
        gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, behind);
        gl.blitFramebuffer(...reads, ...reads, gl.COLOR_BUFFER_BIT, gl.NEAREST);
        gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
        gl.enable(gl.SCISSOR_TEST);
      }
      gl.bindVertexArray(vertexArray);
      gl.bindBuffer(gl.ARRAY_BUFFER, vertexBuffer);
      gl.bufferData(gl.ARRAY_BUFFER, bytes(), gl.STREAM_DRAW, vertices, count * VERTEX_BYTES);
      gl.drawArrays(gl.TRIANGLES, 0, count);
    },

    /// GXSetCopyClear's colour and depth into a rectangle, under the colour, alpha and depth write controls.
    clear(rect, registers) {
      const data = view();
      const bp = (n) => data.getUint32(registers + 4 * n, true);
      const colour = (bp(0x41) >> 3 & 1) !== 0, alpha = (bp(0x41) >> 4 & 1) !== 0 && (bp(0x43) & 7) === 1;
      gl.enable(gl.SCISSOR_TEST);
      gl.scissor(data.getInt32(rect, true), data.getInt32(rect + 4, true), data.getInt32(rect + 8, true), data.getInt32(rect + 12, true));
      gl.colorMask(...(mask = [colour, colour, colour, alpha])); // the next draw sets its own again
      gl.depthMask((bp(0x40) >> 4 & 1) !== 0);
      gl.clearColor((bp(0x4F) & 0xFF) / 255, (bp(0x50) >> 8 & 0xFF) / 255, (bp(0x50) & 0xFF) / 255, (bp(0x4F) >> 8 & 0xFF) / 255);
      gl.clearDepth((bp(0x51) & 0xFFFFFF) / 16777215);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    },

    /// The card's frame buffer into the module's copy of it, for what reads pixels: copies to textures.
    read(rect, color, depth) {
      const data = view();
      let left = data.getInt32(rect, true), top = data.getInt32(rect + 4, true);
      const right = Math.min(EFB_WIDTH, left + data.getInt32(rect + 8, true)), bottom = Math.min(EFB_HEIGHT, top + data.getInt32(rect + 12, true));
      left = Math.max(0, left), top = Math.max(0, top);
      const width = right - left, height = bottom - top;
      if (width <= 0 || height <= 0) return;
      counts.reads++;
      resolve(left, top, width, height, gl.COLOR_BUFFER_BIT | (depth ? gl.DEPTH_BUFFER_BIT : 0));
      const rows = new Uint8Array(width * height * 4);
      const memory = bytes();
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, plain);
      gl.readPixels(left, top, width, height, gl.RGBA, gl.UNSIGNED_BYTE, rows);
      for (let y = 0; y < height; y++) memory.set(rows.subarray(y * width * 4, (y + 1) * width * 4), color + ((top + y) * EFB_WIDTH + left) * 4);
      if (depth) {
        // the depth texture drawn as bytes (low, middle, high) and read; the fourth byte is the unused high
        // one. The draws after this may come with no new state, so everything it changes is put back.
        const scissor = gl.isEnabled(gl.SCISSOR_TEST), blend = gl.isEnabled(gl.BLEND), test = gl.isEnabled(gl.DEPTH_TEST), cull = gl.isEnabled(gl.CULL_FACE);
        gl.bindFramebuffer(gl.FRAMEBUFFER, depthBytes);
        gl.disable(gl.SCISSOR_TEST), gl.disable(gl.BLEND), gl.disable(gl.DEPTH_TEST), gl.disable(gl.CULL_FACE);
        gl.colorMask(true, true, true, true);
        gl.useProgram(depthProgram);
        gl.bindVertexArray(emptyArray);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
        gl.readPixels(left, top, width, height, gl.RGBA, gl.UNSIGNED_BYTE, rows);
        for (let k = 3; k < rows.length; k += 4) rows[k] = 0;
        for (let y = 0; y < height; y++) memory.set(rows.subarray(y * width * 4, (y + 1) * width * 4), depth + ((top + y) * EFB_WIDTH + left) * 4);
        if (scissor) gl.enable(gl.SCISSOR_TEST);
        if (blend) gl.enable(gl.BLEND);
        if (test) gl.enable(gl.DEPTH_TEST);
        if (cull) gl.enable(gl.CULL_FACE);
        gl.colorMask(...mask);
        gl.useProgram(current);
      }
      gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
    },

    /// A finished frame to the canvas, turned the right way up and scaled to its size.
    present(rect) {
      const data = view();
      const left = data.getInt32(rect, true), top = data.getInt32(rect + 4, true), width = data.getInt32(rect + 8, true), height = data.getInt32(rect + 12, true);
      counts.presents++;
      resolve(left, top, width, height, gl.COLOR_BUFFER_BIT);
      gl.disable(gl.SCISSOR_TEST);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, plain);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
      gl.blitFramebuffer(left, top + height, left + width, top, 0, 0, canvas.width, canvas.height, gl.COLOR_BUFFER_BIT, gl.LINEAR);
      gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
    },
  };
}
