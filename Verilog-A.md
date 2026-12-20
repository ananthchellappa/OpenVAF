This document lists new supported constructs since transition to OSDI 0.4. 

Features up to and including OSDI 0.4
=====================================
- OSDI descriptor size for traversing the OSDI descriptor table in simulators not supporting OSDI 0.5 
- Support for reading param given flags of parameters in the instance and model data structures. This is pretty much self-explanatory. Look at the [OSDI 0.5 header file](openvaf/osdi/header/osdi_0_5.h). This one takes care of issue #76 in the original repository. 
- Support for writing nonzero resistive and reactive Jacobian contributions to an array of doubles. 
- List of model inputs (node pairs). 
- Functions for loading Jacobians with offset (for harmonic balance analysis). 
- --dump-unopt-mir, --dump-mir, --dump-unopt-ir, and --dump-ir options for dumpring the (unoptimized) MIR and LLVM IR. 
- Support for $fatal, $finish, and $stop. 
- Loops no longer crash the compiler. 
- Natures, disciplines, and the corresponding attributes exposed in OSDI API. 
- Natures of unknowns and residuals exposed in OSDI descriptor. TODO: switch branches and implicit equations. 
- $bound_step() fixed. 
- Initalization of instance parameters from model defaults now works. 
- Access to noise source type and parameters (white and flicker noise). 
- limexp() is now a stateless builtin (not an operator) so it can be used in conditionals that depend on OP. 

Verilog-A features supported by OpenVAF-Reloaded (OSDI 0.4->0.5)
================================================================

Verilog-A constructs that do not introduce hidden state
-------------------------------------------------------
- `absdelay()`
- indirect branch assignment, i.e. 
  `V(out) : 2*V(pin,nin) == 1;`
- bus-style net declarations, e.g. 
  `input [0:3] d;`  
  The range and the index of a bit are known when the module is compiled: they are made of integer literals and integer operators (``[0:`W-1]``, ``d[`W-1]``), and the index may name a genvar inside a loop on it (see [Analog for-loops with a genvar](#analog-for-loops-with-a-genvar))
- analog for-loops with a genvar: `genvar i;`, `for (i = 0; i < 4; i = i + 1) I(n[i]) <+ ...;` (see [Analog for-loops with a genvar](#analog-for-loops-with-a-genvar))
- arrays of variables: `real z[0:7] = '{8{0.0}};`, `integer n[1:4] = '{1, 2, 4, 8};`, `z[i] = z[i-1];`, `z = '{V(in), z[0], z[1]};` (see [Arrays of variables](#arrays-of-variables))
- arrays of parameters: `parameter real c[0:3] = '{1.0, 2.0, 3.0, 4.0};`, set by the simulator as one parameter with four values (see [Arrays of parameters](#arrays-of-parameters))
- vector branches: `branch (a, b) br;` with buses `a` and `b` declares one branch for each pair of their nets, `I(br[i]) <+ g*V(br[i]);`; also from a bus to a scalar net and from a bus to the ground, with a part of a bus as a terminal (`branch (a[1:2], c) bp;`), with a range on the name (`branch (a, b) br[5:2];`), and the branch of a bus port (`branch (<o>) po;`, `I(po[0])`); in the module of an instance as well, with an element by a path from the module that has the instance (`V(x1.br[1])`, `I(x1.po[0])`) (see [Vector branches](#vector-branches))
- local parameters: `localparam real area = w * l;` and the parameters of a named block have the value of their expression and cannot be set, not by the simulator and not by an instantiation (see [Local parameters](#local-parameters))
- parameter dependence: with `(* type = "instance" *) parameter real w = 1.0;` the parameter of the model `parameter real area = w * l;` has a value for each instance, and a range `from [0:w)` is that of the instance (see [Parameter dependence](#parameter-dependence-a-parameter-that-reads-one-of-the-instance))
- the repeat statement: `repeat (6) x = x - (x*x - V(a))/(2*x);` (see [The repeat statement](#the-repeat-statement)). The statement keeps nothing between two evaluations. A variable that is assigned only in its statement is hidden state with `-s`, as with a `while` or a `for` loop: assign it in front of the loop
- jump statements: `break;` and `continue;` in a `while`, a `repeat` and a `for` loop on a variable, `return expr;` in an analog function (see [Jump statements](#jump-statements))
- `laplace_nd`, `laplace_np`, `laplace_zd`, and `laplace_zp`
- `analysis()` with one name or with a list: `analysis("ac", "noise")` is 1 if one of the names is the analysis that runs (Verilog-AMS 2023, 4.6.1). Which names are true in which evaluation is the simulator's side
- `$clog2(n)`, `$rtoi(x)` and `$itor(n)` (see [`$clog2`, `$rtoi` and `$itor`](#clog2-rtoi-and-itor))
- module instantiation (via flattening). A port is connected to a net, to a bit or a part of a bus, or to a concatenation of these: `bus4 x1({a, c, w[1:0]}, b);`. A net between instances need not be declared, and a net of a discipline without a flow (`voltage`) connects to a port with one (see [Instantiations](#instantiations-port-connections-and-the-messages-of-a-file-that-has-one)). In the module of an instance `$param_given` and `$port_connected` are what the instantiation says, and a parameter is assigned by order, by its name or by an alias: `nmos2 #(.trise(5)) m1(d, g, s, b);` (see [The parameters of an instantiation](#the-parameters-of-an-instantiation-param_given-and-port_connected)). An instance is a scope of its own: its named blocks are blocks of the instance, so that a module with a named block has more than one instance, and its parameters keep their attributes (see [The names of an instance](#the-names-of-an-instance))
- escaped identifiers, `` \\net+1 ``: the name is the text between the backslash and the white space (see [Escaped identifiers](#escaped-identifiers))
- the flows at a node from the branches to other nodes are in its equation: `I(q) <+ 2.0 * V(q); I(a, q) <+ 1m;` has a solution (see [The flows at a node from the branches to other nodes](#the-flows-at-a-node-from-the-branches-to-other-nodes))
- a product of two values that depend on the potential of a node of a noise network, `V(q) * (1.0 + V(q))`, compiles and has its derivative in the matrix (see [A product at a node of a noise network](#a-product-at-a-node-of-a-noise-network))
- a capacitor in a noise network: `I(q) <+ V(q) / r + ddt(c * V(q)) + white_noise(pwr, "n");` has the pole at 1 / (2 pi r c) in its noise (see [A capacitor in a noise network](#a-capacitor-in-a-noise-network))
- a net that is tied to the reference node and to another net, `V(n1) <+ 0; V(n1, n2) <+ 0;`: both are the reference node in ngspice as well, in whatever order the statements are (see [A net that is tied to the reference node and to another net](#a-net-that-is-tied-to-the-reference-node-and-to-another-net))
- a `ddt` whose argument is the value of another `ddt` or of a noise source: `ddt(ddt(V(a, b)))`, `x = ddt(...);` with `ddt(x)`, `ddt(white_noise(...))` (see [An operator in the argument of ddt, and the noise of a source with an unknown of its own](#an-operator-in-the-argument-of-ddt-and-the-noise-of-a-source-with-an-unknown-of-its-own))
- the noise of a source that is multiplied by a value of the solution (`sqrt(abs(i)) * white_noise(pwr, "shot")`), that more than one branch reads, or that is the argument of a `ddt` (see [An operator in the argument of ddt, and the noise of a source with an unknown of its own](#an-operator-in-the-argument-of-ddt-and-the-noise-of-a-source-with-an-unknown-of-its-own))
- an analog operator in the argument or in the initial condition of an `idt` without a reset: `idt(idt(x, 0.5), 0.25)`, `idt(absdelay(x, td), 0.25)`, `idt(x, idt(y, 0.0))` have an operating point; a `ddt` that nothing reads, and a noise source in a `ddt` in a module of any size, compile (see [Noise models made by a generator](#noise-models-made-by-a-generator))
- an expression has the value that it has as it is written: `(a + b) * c`, `sqrt(x * x)`, `asin(sin(x))`, `acos(cos(x))`, `atan(tan(x))` and `acosh(cosh(x))` were replaced by expressions with another value, in the flows of a model, their derivatives and the noise, and in HiSIM2 and HiSIM_HV (see [Rules of the simplifier that changed a value](#rules-of-the-simplifier-that-changed-a-value))
- a net that is declared ground, `ground gnd;`: its node is the reference node of the simulator, also where the net is a port of the module or of the module of an instance; a net that nothing is connected to is no unknown of the simulator either (see [A net that is declared ground](#a-net-that-is-declared-ground))
- the compiler directives of Verilog and Verilog-AMS that an analog block has no use for (`` `timescale ``, `` `default_nettype ``, `` `begin_keywords `` and the others) are read, and `__VAMS_ENABLE__` is defined (see [Compiler directives](#compiler-directives))
- `` `__FILE__ `` and `` `__LINE__ `` (see [`__FILE__` and `__LINE__`](#__file__-and-__line__))
- the escape sequences of a string literal: `\n`, `\t`, `\\`, `\"` and `\ddd` (see [Special characters in strings](#special-characters-in-strings))
- the order of two strings, `name < other`, `<=`, `>` and `>=`, and the conditional operator with two strings, `sel ? "on" : "off"` (see [The operators of strings](#the-operators-of-strings))
- `ddx()` by the potential of a node or by the flow of a branch, also of a value that is itself a derivative (`ddx(ddx(q, V(g)), V(d))`), with the derivatives of its value in the matrix of the simulator (see [The derivative operator ddx](#the-derivative-operator-ddx))
- the flow of an unnamed branch read against the direction of its contribution, `x = I(c, a);` with `V(a, c) <+ ...` or `I(a, c) <+ ...`, in front of the contribution or behind it (see [The direction of an unnamed branch](#the-direction-of-an-unnamed-branch))
- `ddx()` of a value with a noise source in it, or with the potential of a net that carries nothing but noise: `x = white_noise(pwr, "n") * V(a); I(b) <+ k * ddx(x, V(a));` has the noise of the source in the flow, and `ddx(V(q) * V(a), V(q))` is `V(a)`; a noise source in the power of another one compiles (see [A function that reads a value of noise](#a-function-that-reads-a-value-of-noise))
- `$simparam("name", expr)` is `expr` where the simulator does not have the parameter, with the derivatives of `expr` in the matrix; the name of `$simparam` and of `$simparam$str` is a string literal, a string parameter or a string variable; the value of `$simparam$str` is a string (see [`$simparam` and `$simparam$str`](#simparam-and-simparamstr))
- the flow into a port, `I(<a>)` and `I(pa)` with `branch (<a>) pa;`: what the circuit delivers to that terminal, with the charges and the noise of the module in it; it read 0 A. In the module of an instance it is what that instance takes from the net that its port is connected to. The flow into a bit of a bus port, `I(<a[1]>)`, with an index that is an integer, a constant expression or a genvar of a loop: it was a syntax error (see [The flow into a port](#the-flow-into-a-port))
- a flow on the branch of a potential of zero (`if (r > 0) I(a, b) <+ V(a, b) / r; else V(a, b) <+ 0; I(a, b) <+ white_noise(...)`): the two nets are one node, also where the potential of zero stays a branch for the flow into a port, see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero)
- a flow of zero behind a potential of zero (`V(a, b) <+ 0; if (open) I(a, b) <+ 0;`): the branch is open where the flow of zero is reached, under a condition of parameters or one that depends on the solution, see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero)
- a potential of zero that is not known at the set-up of the instance (its condition depends on the solution, or on a variable that an event statement assigns and that is kept with `-s`): a source of 0 V while it holds, with a flow behind it nothing, as on the one node that the simulator makes where it is known; BSIM4 with `-s` drew no current at all while its choices were such variables, see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero)
- the flow of a potential of zero (`V(a, n) <+ 0; I(c) <+ 2.0 * I(a, n);`, the ammeter of the language): what the rest of the circuit sends through the branch, where it read 0 A; and the flow of a branch beside a potential of zero, a source of flow or a source of potential: that of a source of potential read 0 A as well (see [The flow of a potential of zero](#the-flow-of-a-potential-of-zero))
- a flow probe (`I(c) <+ 2.0 * I(a, b);` with nothing contributed to the branch between `a` and `b`, the input of a source that a current controls): the branch has a potential of zero, as the standard says, where it was open and its flow read 0 A; a warning where such a probe is a short across a branch with a contribution, and an error for the potential of a branch that is a flow probe (see [A flow probe](#a-flow-probe))
- a warning where a contribution discards what was contributed to its branch before, a potential behind a flow or a flow behind a potential (the lint `contribution_discarded`): the BSIM4 as it is distributed loses the resistances of its body network that way, and has no solution with `rbodymod=1` (see [A contribution that discards another](#a-contribution-that-discards-another))
- the noise of a branch whose flow is an unknown, for devices in parallel: a flow with noise that the module reads (`I(a, b) <+ ... + white_noise(...); x = I(a, b);`), and a branch that is a flow in one arm of an `if` and a potential in the other. m devices have m times the noise power of one, where they had m * m * m times (see [The noise of a branch whose flow is an unknown](#the-noise-of-a-branch-whose-flow-is-an-unknown))
- `$discontinuity`
- monitored events `cross()`, `above()`, `timer()`, and `absdelta()`, and lists of events (see [Monitored events](#monitored-events))
- named events: `event a;`, `-> a;`, `@(a)` (see [Named events](#named-events))

Verilog-A constructs that introduce hidden state
-------------------------------------------------------
Hidden state is persistent for all NR iterations of the same timepoint. 
- `initial_step` and `final_step` global events (not a variable that `@(initial_step)` gives a value from the parameters at the top of the analog block, see [A statement of `@(initial_step)` that computes from the parameters](#a-statement-of-initial_step-that-computes-from-the-parameters))
- `slew()`
- `last_crossing()`
- `transition()`, and `` `default_transition 1n `` for the rise and fall time of the calls that have none (see [The default transition time](#the-default-transition-time))
- `$random` and `$arandom` (`type` argument for `$arandom` not supported yet)
- `$dist_*` and `$rdist_*` family (`type` argument not supported yet)
- `$table_model()` with the samples in arrays, `I(d, s) <+ $table_model(V(g, s), V(d, s), vgs, vds, ids, "1L,3LC");`, or in a file, `I(d, s) <+ $table_model(V(g, s), V(d, s), "ids.tbl", "1L,3LC");`. An instance keeps the samples of the arrays of each call, without `-s` as well; the samples of a file are read by the module and shared by the instances of the library. The module does the look-up itself: it needs nothing of the simulator (see [The table model](#the-table-model))
- `noise_table()` and `noise_table_log()`, the noise whose power over frequency is a table: `I(a, b) <+ noise_table(pairs, "meas");` with the pairs of a frequency and a power in an array parameter, `noise_table_log('{1, 1e-18, 1e6, 1e-24})` with an assignment pattern, `noise_table("spectrum.tbl")` with a file. An instance keeps the pairs of a vector, without `-s` as well; the pairs of a file are read by the module. The module looks the power up when the simulator asks it for its noise at a frequency: a simulator that runs a noise analysis of a module with white noise needs nothing more (see [Noise tables](#noise-tables))
- `idt(expr, ic, assert)`, the time integral with a reset. Its hidden state is kept without `-s` as well (see [Time integral with a reset](#time-integral-with-a-reset))

OSDI API features
-----------------
- `absdelay()` API
- Access to stored Jacobian values
- Hidden state rotation (`accept()`)
- `transition()` API
- `$discontinuity` API
- simplification of the nature/discipline API
- Jacobian entry constness API
- monitored events API

Compilation of Verilog-A modules
================================
Models are by default compiled without hidden state support. This is appropriate for compiling compact models that are not supposed to have hidden state, and even if they do, it does not affect the model's output (unintentionally introduced hidden state without consequences). 

To compile a device with hidden state support the command line option `-s` (`--hidden-state`) must be given. To inspect the list of hidden states of a model after the compilation is finished, pass the `--dump-hs` command line option. For Verilog-A constructs that introduce hidden state to work properly you must compile with `-s` and use a simulator that properly supports it (VACASK at this point). `--dump-hs` turns `-s` on.

An output variable (one with a `desc` or `units` attribute) is never hidden state, with one exception: one that the statement of an event assigns is kept like any other variable (see [Output variables that the statement of an event assigns](#output-variables-that-the-statement-of-an-event-assigns)).

One construct keeps hidden state without `-s` as well: the reset of `idt(expr, ic, assert)`. A module that uses it needs a simulator that calls `accept()`, however it is compiled (see [Time integral with a reset](#time-integral-with-a-reset)).

See the tests and demos in VACASK to find out more. 

Macros can be defined on the command line. `-D NAME=VALUE` defines the macro `NAME` with the text `VALUE`, just like `` `define NAME VALUE `` at the top of the root file. The text may contain operators and spaces, and a macro with arguments works too (`-D "SUM(x,y)=(x)+(y)"`). `-D NAME` defines the macro without a text, just like `` `define NAME ``: `` `ifdef NAME `` is true and `` `NAME `` expands to nothing. A `` `define `` of the same name in the source overrides the command line with the `macro_overwritten` warning. To make a value in the source a default that the command line can override, guard it with `` `ifndef NAME ``. 

The compilers that this document compares with
==============================================
Where a section says what was there "before", that is this compiler at the commit before the change. Two other compilers are named:

- **The release v24.0.2mob** is the binary release of 25 August 2026 of the repository `OpenVAF/OpenVAF-Reloaded` (its branch `mob`). That repository is not the upstream of this fork. The two have most of their code in common and not all of it: the release has noise tables of its own, for instance, where upstream's branch refuses them. What the release does was measured with its binary. Nothing here concludes from the release what upstream's branch does.
- **Upstream's branch `mb-experimental`** is that of `OpenVAF-Reloaded/OpenVAF`, the upstream of this fork. What a section says of it was read in its source as it was when the section was written (up to its commit `cdade270`, from which the work described here started); it was not built. Since then upstream has taken 14 of the corrections of this fork in, and this fork has taken upstream's branch in as it was at its commit `dbfb4a37` (15 December 2026): the built-in functions `expm1()` and `ln1p()`, the spellings `$min`, `$max` and `$abs`, and `ddx()` by `$abstime` come from there.

Monitored events
================
The event functions `cross()`, `above()`, `timer()`, and `absdelta()` are accepted in event expressions, alone or in a list separated by `or` or `,`, also together with `initial_step` and `final_step`:
```verilog
@(cross(V(clk) - vth, +1, ttol)) held = V(in);
@(initial_step or timer(0, period)) n = n + 1;
```
The compiler describes a monitored event, the simulator schedules it. The compiled module does not detect events and does not control the timestep, so a simulator is free in how it finds a crossing and places the timepoint, and can change that without the models being compiled again.

Every call of an event function is one entry (`OsdiEvent`) of the events table in the descriptor (`event_count`, `events`), in the order of the source. An event control that is never reached, as in `if (0) begin @(cross(V(in))) x = 1; end`, has no entry, see [Statements that are never reached](#statements-that-are-never-reached):
- `kind` is the event function (`EVENT_CROSS`, `EVENT_ABOVE`, `EVENT_TIMER`, `EVENT_ABSDELTA`). A named event that is waited for is an entry of the same table with the kind `EVENT_NAMED`, see [Named events](#named-events).
- `args_offset` is the offset of `num_args` doubles in the instance data. Every `eval()` stores the arguments of the event function there, in the order of the Verilog-AMS LRM. `num_args` is the number of argument slots of the kind (cross 5, above 4, timer 4, absdelta 5), whatever the call gives. Bit i of `args_given` is set if argument i was given in the source. An argument that was not given is stored as 0 and the simulator applies the default of the LRM. A null argument is an argument that was not given: its bit in `args_given` is clear, its slot holds 0 and is not read.
- `trigger_offset` is the offset of an integer in the instance data that only the simulator writes. `eval()` executes the statement of an event control if the trigger of one of its events is nonzero (or one of its global events is active).

The simulator decides when an event occurs: it detects it, places a timepoint within the tolerances, sets the trigger for the evaluations of that timepoint, and clears it afterwards. It must clear the triggers before the first evaluation and should keep them unchanged during the NR iterations of a timepoint. It may set a trigger while it solves the timepoint or only for one more evaluation of the solved timepoint before `accept()`.

A simulator that schedules the events of the table sets `SCHEDULES_EVENTS` in `OsdiSimInfo.flags` of every `eval()`. A module with at least one event that is evaluated without it reports this through `osdi_log` at `LOG_LVL_WARN`, once per module (not once per instance, also if instances are evaluated in parallel; once for as long as the library is loaded). The message contains the module name and the words `does not schedule`:
```
module 'old_cmp': this simulator does not schedule monitored events (cross, above, timer, absdelta, named events); the statements they guard never run
```
The module then goes on as before (triggers clear, statements do not run). It is a warning, not an error: a `@(cross(...)) ;` that only asks for a timepoint is still a usable model without it. A simulator that never sets unknown flag bits gets the warning with no change on its side (ngspice 45.2, ngspice 54 and VACASK 0.3.4 print it). A simulator that sets the flag but does not schedule the events of some kind must not simulate a module that uses that kind, because its events would never occur.

Monitored events do not need hidden state and work with and without `-s`. Without `-s` a variable assigned in the statement of an event is not kept for the next evaluation and global events are always active, but an event with an empty statement still asks the simulator for a timepoint. The compiler warns where a module loses a value that way, see [Values of an event statement that are lost](#values-of-an-event-statement-that-are-lost).

With `-s` a variable that the statement of an event assigns is kept for the next timepoint if its value can be observed there. That includes a variable that is read only by an argument of an event function or of `transition()`, because the simulator reads those arguments:
```verilog
@(initial_step) th = 0.3;
@(cross(V(in) - th, +1)) th = th + 0.2;    // the threshold moves up with every crossing
```

Like an analog operator, an event function must be reached in every evaluation: it is not allowed under a condition that is not constant nor in the statement of another event.

An optional argument before `enable` may be a null argument (two adjacent commas, Verilog-AMS 2023, Syntax 5-13). It stands for the default:
```verilog
@(cross(V(clk) - vth, , ttol)) held = V(in);    // dir is null
@(cross(V(in) - vth, +1, , , en)) n = n + 1;    // time_tol and expr_tol are null
```
```
cross    ( expr [ , dir|null [ , time_tol|null [ , expr_tol|null [ , enable ] ] ] ] )
above    ( expr [ , time_tol|null [ , expr_tol|null [ , enable ] ] ] )
timer    ( start [ , period|null [ , time_tol|null [ , enable ] ] ] )
absdelta ( expr , delta [ , time_tol|null [ , expr_tol|null [ , enable ] ] ] )
```
Besides these positions of these four functions, only the zeros of `laplace_zp` and `laplace_zd` take a null argument (see below). A null argument anywhere else (the first argument, `delta`, `enable`, an argument of any other function or system task) is an error that names the function and the position. Null arguments after the last argument that is given mean the same as leaving them off: `cross(e, , )` gives the table entry of `cross(e)`. A list with more positions than the function has arguments is an error of the argument count. For the simulator a null argument is an argument that was not given: the default.

One comma behind the last argument of a call that is not one of these four functions (`pow(x, 2, )`) is not a null argument. It is ignored, as it was before null arguments were supported.

The zeros of a Laplace transform filter may be a null argument (Verilog-AMS 2023, 4.5.11: "The zeros argument may be represented as a null argument"). The filter has no zero then, and its numerator is 1:
```verilog
V(out) <+ laplace_zp(V(in), , '{-1e6, 0});        // 1 / (1 + s/1e6), the same as laplace_np(V(in), '{1.0}, '{-1e6, 0})
V(out) <+ laplace_zd(V(in), , '{1.0, 2e-6, 1e-12}); // the same as laplace_nd(V(in), '{1.0}, '{1.0, 2e-6, 1e-12})
```
It is compiled as that other form, so a message about such a call (an analog operator in a function, or under a condition) names `laplace_np` or `laplace_nd`. The poles, the denominator and the numerator of `laplace_nd` and `laplace_np` must be given.

`above()` occurs in a transient when its expression crosses zero from below, and the time point is placed as for `cross()`. Unlike `cross()` it also occurs where no time passes (Verilog-AMS LRM 5.10.3.2): in an operating point if the expression is positive there, and at a point of a DC sweep if it has crossed zero from below since the point before. The simulator decides that as well. It solves the point first with the trigger clear; if the event occurs, it sets the trigger and solves the point again, so that the solution includes what the statement assigned, and keeps the trigger set for every later evaluation of that point. An event occurs once at a point. The compiled module is the same for all analyses.

The LRM does not say what a crossing is when the expression is exactly zero at a time point, for example at the corner of a piecewise-linear source that lies on a threshold. That is part of the detection and is decided by the simulator. The recommended rule: an event is a change of sign, and zero is not a sign. An expression that touches zero and turns back then has no event, the events of `cross(expr, +1)` and `cross(expr, -1)` alternate, and a comparator that is set by one and reset by the other is in the state of the sign its input last had.

Open question: `absdelta()`. The LRM (5.10.3.4) allows it only in `initial` and `always` blocks of Verilog-AMS, which Verilog-A does not have. OpenVAF accepts it in an analog block and describes it in the table; whether a simulator should schedule it there is not settled.

Named events
------------
A named event (Verilog-AMS 2023, 5.10.4) is declared in a module, triggered by the statement of an event control, and waited for by event controls:
```verilog
event hit, chain;
analog begin
    @(hit) nb = nb + 1;                                           // waits; stands before the trigger in the text
    @(cross(V(in) - vth, +1, 1p)) begin na = na + 1; -> hit; end
    @(hit) begin nc = nc + 1; -> chain; end
    @(chain or cross(V(in) - vth, -1, 1p)) nd = nd + 1;
    @hit ne = ne + 1;                                             // the form without parentheses
end
```
The language:
- `event a, b;` as a module item declares named events. Arrays of events (`event a[0:3];`) and hierarchical names (`-> top.a;`, `@(top.a)`) are not supported: an error says so.
- "An event name shall be declared explicitly before it is used" (5.10.4): a trigger or an event expression that names an event declared further down in the source, or not at all, is an error.
- `-> a;` is a statement. It is allowed only inside the statement of an event control (directly, or in its `begin ... end`, `if`, `case`, loop). Anywhere else it is an error. The name must be that of a named event of the module.
- `@(a)`, `@a`, and `a` as a member of an `or` / `,` list are event expressions. A named event is not a value: `x = a;`, `a = 1;`, `V(a)`, `cross(a)` are errors. Like an event function, a named event is not waited for under a condition that is not constant, be it that of an `if`, a `case` or a loop: "Event control statements (e.g.: timer, cross) cannot be used inside conditional statements unless the conditional expression is a constant expression" (Verilog-AMS 2023, 5.8.4), and in a looping statement "Event control statements are not allowed" (5.9). Nor is it waited for in the statement of another event control (the LRM does not allow nested event control statements).
- `event` is the reserved word it was before named events were supported. It starts a declaration of named events only as a module item in front of a name. A source that uses it as the name of something else is rejected as before (`reserved keyword 'event' was used as an identifier`). `->` is one token and no operator of an expression: `x = a->b;` is a syntax error.
- Every instance of a module that is instantiated in another module has its own named events.

The compiler describes, the simulator schedules:
- Each named event that some statement waits for is one entry of the events table, where its first `@` stands in the source: `kind` is `EVENT_NAMED` (4), `num_args` is 1, `args_given` is 1, and it has the usual trigger. All `@(a)` of the module share the one entry and its trigger. An `@(a)` that is never reached does not count: the entry stands where the first one that can be reached does, and there is none if no such statement waits for the event.
- Argument 0 is `raised`, a double like every argument: the module writes it in every `eval()`, nonzero if a `-> a` statement ran in that evaluation, zero otherwise.
- A named event that is triggered but that nothing waits for has no entry and its trigger statement does nothing. A named event that is waited for but never triggered has an entry whose `raised` is always 0.
- The compiled module does not decide when a named event occurs. It only reports `raised` and reads triggers: the statement of `@(a)` runs when the trigger of the entry of `a` is set, and the statement of `@(a or cross(...))` when the trigger of either entry is set, once.

The rule for the simulator: a named event occurs at a point at which a statement that ran there raised it. "Ran there" means: in the event evaluation of an accepted timepoint, or in the solve of an operating point / sweep point (where `@(initial_step) -> a;` or the statement of an `above()` can raise it).
- At an accepted timepoint: after the event evaluation the simulator reads `raised` of every named event. For those that are raised and have not occurred at this point yet it evaluates once more, with exactly their triggers set and every other trigger clear, and repeats this while new named events are raised. A named event occurs at most once at a point, so a ring of events (`@(a) -> b; @(b) -> a;`) ends, and so does an event whose statement triggers it (`@(a) -> a;`).
- Each of these evaluations is an event evaluation like the first one: `accept()` keeps what its statements assigned, and the simulator calls it before the next evaluation of the point, which then starts from that state. Without that `accept()` the next evaluation starts once more from the state before the point and what the statements of the evaluation before assigned is lost.
- What `accept()` reports has to be read after each of these calls, and each gets the `dt` and the time of the point (`dt` is the step that led to the point, not 0, although no time passes between these evaluations): `accept()` clears `tbegin`, the start time, of a `transition()` whose input did not change since the `accept()` before (and when `dt` is 0), so a simulator that looks only after the last `accept()` of the point never sees a transition that the first evaluation posted.
- The evaluation that follows one of these `accept()` calls is at the time of the state that was just accepted: no time has passed since. The simulator tells it `dt = DBL_MIN` (the smallest positive normal double) and neither `INITIAL_STEP` nor `FINAL_STEP`, whose statements ran in the first evaluation of the point. With the step as `dt` a `slew()` moves a second step from the accepted state and `last_crossing()` puts a change of this instant back into the step that is over; with `dt = 0` the module takes the point for one without time, and `slew()` and `transition()` return their input.
- In an operating point / sweep point: the same idea in the form `above()` already has there. The point is solved again with the triggers of the raised named events set in addition to those already set, until no new one is raised.
- An evaluation with `FINAL_STEP` (the simulator tells the module that the analysis has reached its last point) is an event evaluation of that point: the rule for an accepted timepoint applies to what it raises.
- The statements of every `@(a)` therefore run once at that point, wherever they stand in the text.

Named events work with and without `-s`, like the other events, and a module with a named event in its table gives the warning above to a simulator that does not schedule events. Without `-s` global events are always active, so `@(initial_step) -> a;` raises `a` in every evaluation. With `-s` a variable that only decides whether an event is raised (`if (n == 3) -> a;`) is hidden state.

Values of an event statement that are lost
------------------------------------------
"The procedural statements following the event expression is executed whenever the event described by the expression changes. The analog event detection is non-blocking, meaning the execution of the procedural statement is skipped unless the analog event has occurred." (Verilog-AMS 2023, 5.10). So what the statement of an event assigns is of use only if the variable still has it when something reads it. There are two ways in which a module loses it, and the compiler warns about both. Nothing that is compiled depends on the warnings: a module is the same library with them, without them and with either turned off.
```verilog
real held;                                       // a sample and hold
analog begin
    @(cross(V(in) - 0.5, +1)) held = V(in);
    V(out) <+ held;
end

real x;                                          // meant as a pulse
analog begin
    x = 0;
    @(cross(V(in) - 0.5, +1)) x = 1;
    I(out) <+ V(out) - x;
end
```
The first module holds what it sampled only with `-s`. Without `-s` nothing is kept from one evaluation to the next: `held` is 0 in every evaluation that does not run the statement, and the output stays at 0. The second module never shows the 1, with `-s` and without: every evaluation sets `x` to 0 before it is read, so the 1 exists only in the evaluation that runs the statement. A simulator may set the trigger of an event while it solves the timepoint, or only for one more evaluation of the solved timepoint (ngspice does the latter): the 1 is then in no solution, and otherwise in the solution of that one timepoint. (In ngspice the output of both modules is 0 V at every timepoint of a transient with two crossings; the first one holds 0.5 V from the first crossing on when it is compiled with `-s`.)

The terms.
- A monitored statement is an event control all of whose events are `cross()`, `above()`, `timer()`, `absdelta()` or named events; an event control with `initial_step` or `final_step` in its list is a global statement.
- A variable is assigned by an assignment, by a call of an analog function that has it as an `output` or `inout` argument, and by `$random(seed)`, `$dist_*(seed, ...)`, `$rdist_*(seed, ...)` with the variable as the seed.
- A read of a variable is not preceded by an assignment if there is a path through the analog block from its start to the read on which the variable is not assigned, where a monitored statement runs or not, a loop makes no pass or one, a `case` without `default` takes an arm or none, an `if` takes either branch (the branch that the condition selects if the condition is an integer literal), and a global statement runs or not with `-s` and always without `-s`. Every read counts: in a statement, in a condition, in the statement of an event, in an argument of an event function or of an analog operator.
- Such a read is in doubt if it stands in a loop under a condition inside that loop, and every pass of the loop assigns the variable behind it: the condition may be there to keep the first pass from reading (`if (i > 0) acc = acc + prev; prev = ...;`). A variable all of whose reads of this kind are in doubt gets no warning.
- Such a read sees the event if it stands outside of the statements of events, behind an assignment to the variable in a monitored statement: in the evaluation of that event it has the value of the event. A read in front of that assignment, one in the statement of a monitored event (`n = n + 1`), and one in the statement of a global event (which is written for the first or the last point of an analysis) have only what the variable has kept.
- The right-hand side of a contribution reads a variable directly if the read is not inside an argument of an analog operator (`ddt`, `idt`, `idtmod`, `absdelay`, `transition`, `slew`, `last_crossing`, the Laplace and Z filters) or of `$limit`. Without `-s`, `transition()` and `slew()` are compiled as their first argument, so a read there is a direct one.
- The value of a variable goes on into another one if an assignment to that one reads it or stands under a condition that reads it (also through the output argument of an analog function), and from there into what that one goes on into. The order of the statements is not looked at for this.
- Something takes up a value that is there in one evaluation: a system task (`$strobe`, `$bound_step`, `$finish`, ...), a random or noise function, `last_crossing()`, the `assert` argument of `idt()`, with `-s` `transition()` and `slew()`, an indirect branch assignment, an analog function with an output argument or with one of these in it. It takes up a variable if it reads it or stands under a condition that reads it, outside of the statements of events. An argument of an event function and of the other analog operators does not (measured in ngspice: a timer whose start an event sets for one evaluation never occurs, and `absdelay()` never shows such a value).

`event_value_not_kept` (L019): a variable is assigned in a monitored statement, that assignment can be the last one to the variable in an evaluation, and a read of the variable is not preceded by an assignment and not in doubt. The warning is given
- without `-s`: the read has the initial value of the variable in every evaluation that does not run the statement (the sample and hold above, a counter `@(cross(...)) n = n + 1;`, a flag that one event sets and the statement of another event reads, a state that `transition()` reads).
- without `-s`, where the only assignment in front of the read stands in the statement of a global event: `@(initial_step) n = 0;` runs in every evaluation without `-s`, so the counter is cleared in each. This is how the standard writes a counter (5.10.2), and it counts only with `-s`.

With `-s` the warning is not given: a variable that a monitored statement assigns and that is read before it is assigned is hidden state, an output variable (one with a `desc` or `units` attribute) as well, see [Output variables that the statement of an event assigns](#output-variables-that-the-statement-of-an-event-assigns).

If every such read sees the event, the module may be written for a value that is there in the evaluation of the event only, and the warning is given only if a contribution reads the variable directly at one of these reads (what a contribution gets in that evaluation is in no solution), if nothing takes up the variable or one that its value goes on into, or if the statement of another monitored event sets the variable back (see below). So these two get no warning: they do without `-s` what they are written for.
```verilog
integer reset;                                   // resets at every tick without -s
analog begin
    @(timer(1, 1)) reset = 1;
    V(out) <+ idt(1.0, 0, reset);
end

integer hit;                                     // prints once per crossing without -s
analog begin
    @(cross(V(in) - 0.5, +1)) hit = 1;
    if (hit) $strobe("crossing at %g", $abstime);
end
```
With `-s` they are different modules: `reset` and `hit` are kept, as the language says, the integral is reset once and stays at its initial condition, and the `$strobe` prints in every evaluation behind the first crossing. Assign the variable in front of the event statement (`reset = 0;`), as the ramp generator of the standard does (4.5.4), and the module is the same in both modes.

A variable that the statement of another event sets back is written to be kept until then, whatever takes it up, and gets the warning:
```verilog
integer rst;                                     // holds the integral from t1 to t2 only with -s
analog begin
    @(timer(t1, per)) rst = 1;
    @(timer(t2, per)) rst = 0;
    V(out) <+ idt(V(in), 0, rst);
end
```
Without `-s` `rst` is 1 in the evaluation of the first event only, and the second statement assigns the 0 that `rst` has already. "Sets back" is: a monitored statement assigns the literal 0 to a variable whose initial value is 0 (in a module without an `analog initial` block), no assignment precedes it in the same evaluation but for those of other monitored statements, and a monitored statement other than this one assigns the variable something else.

The same loss through another variable, without `-s`: the variable that the event assigns is itself assigned in every evaluation before it is read, and an assignment hands its value on to a variable that should carry it to the next evaluation.
```verilog
integer q, qn;                                   // a divider by two with a next-state variable
analog begin
    qn = q;
    @(cross(V(in) - 0.5, +1)) qn = !q;
    q = qn;
    V(out) <+ transition(q, 0, 10n, 10n);
end
```
With `-s` `q` is hidden state and the output toggles; without `-s` `q` is 0 in every evaluation. The warning names both variables (`'q' does not keep the value that the statement of an event assigns to 'qn'`). It follows one assignment that reads the variable directly, outside of the statements of events.

What to do: compile with `-s` (`--hidden-state`). If the value is meant for the evaluation of the event only (a flag for a `$strobe`), assign the variable in every evaluation, in front of the event statement or at the end of the block: no warning is given then, and the module is the same with `-s`.
```
warning[L019]: 'held' does not keep the value that the statement of an event assigns to it
  --> sh.va:7:35
  |
7 |         @(cross(V(in) - 0.5, +1)) held = V(in);
  |                                   ^^^^ assigned here, in the statement of an event
8 |         V(out) <+ held;
  |                   ---- read here: without an assignment in front of it in the same evaluation, 'held' has its initial value
  |
  = without -s nothing is kept from one evaluation to the next: the value exists only in the evaluation that runs the statement of the event
  = help: compile with -s (--hidden-state): 'held' then keeps its value from one evaluation to the next
  = event_value_not_kept is set to warn by default
```

`event_value_not_solved` (L020), with `-s` and without: no read of a variable is not preceded by an assignment (so the variable itself is never kept), the variable is assigned in a monitored statement all of whose events are `cross()` or `timer()`, and the right-hand side of a contribution statement reads the variable directly at a place that this assignment reaches without the variable being assigned in between (the pulse above). Three more things are asked for:
- The value of the variable goes on into no variable that some read finds not preceded by an assignment. With `-s` such a variable is hidden state and can keep the value: `x = hold; @(cross(V(in) - 0.5, +1)) x = V(in); hold = x; V(out) <+ x;` holds what it sampled with `-s` and gets no warning there (without `-s` it gets `event_value_not_kept` for `hold`). An output variable that no statement of an event assigns does not count: it is never kept.
- Nor does the value of such a variable go on into this one, where that variable is one that a monitored statement assigns (or one that the value of such a variable goes on into): the assignment in front of the read can then bring back what the event has left there. `held = keep; @(cross(V(in) - 0.5, +1)) begin keep = V(in); held = keep; end V(out) <+ held;` computes `held` in the statement of the event as it does at the start of every evaluation, holds what it sampled with `-s` and gets no warning there (without `-s` it gets `event_value_not_kept` for `keep`). A variable that is kept and that no event writes does not count: `@(initial_step) base = 0.25;` with `x = base; @(cross(V(in) - 0.5, +1)) x = 1; I(out) <+ V(out) - x;` gets the warning, and its output is 0.25 V at every timepoint.
- The branches of `if` and `case` statements that the event statement stands in and those that the contribution stands in are nested (one list of branches is the start of the other). An event statement under `if (dbg == 1)` and a contribution under `if (dbg == 0)` say nothing about each other.

With `-s`, `transition()` takes up a value that exists for one evaluation: `V(out) <+ transition(x, 0, 10n);` makes a pulse of the `x` above, and is no direct read. Without `-s` it is one, and the warning is given.

What to do: to keep the value, do not assign the variable outside of the statements of events (clear it in the statement of `@(initial_step)`, or of the event that ends the pulse) and compile with `-s`; to make a pulse of it, contribute `transition()` of it and compile with `-s`.
```
warning[L020]: the value that the statement of an event assigns to 'x' exists only in the evaluation that runs the statement
  --> pulse.va:8:35
  |
7 |         x = 0;
  |         - in every evaluation 'x' is assigned before it is read, as it is here
8 |         @(cross(V(in) - 0.5, +1)) x = 1;
  |                                   ^ assigned here, in the statement of an event
9 |         I(out) <+ V(out) - x;
  |                            - this contribution reads the value of the event only in the evaluation that runs the statement
  |
  = a simulator may run the statement of an event in an evaluation of its own, after it has solved the time point (ngspice does): the value then is in no solution; otherwise it is in the solution of that one time point
  = help: to keep the value, do not assign 'x' outside of the statements of events and compile with -s (--hidden-state); for a pulse, contribute transition() of it and compile with -s
  = event_value_not_solved is set to warn by default
```

Both are lints, at the level `warn` by default: they are counted in the summary of the compiler, and a library is written. `--allow event_value_not_kept` (`-A`) turns one off, `--deny event_value_not_kept` (`-E`) makes it an error (no library, exit status 65), `--warn` (`-W`) makes it a warning; `warnings` in place of a name stands for every lint that is a warning. If more than one of these flags names the lint, the strictest one counts, whatever their order: `--warn` brings back a lint that `--allow` or `--allow warnings` turned off, not one that `--deny` or `--deny warnings` made an error. In the source an attribute sets the level: `(* openvaf_allow = "event_value_not_kept" *)`, `openvaf_warn`, `openvaf_deny`, in front of the assignment in the statement of the event, of a `begin ... end` block around it, of the event control statement, of a block around that, or of the module; the innermost one counts. An attribute at the declaration of the variable does not set the level. One warning is given per variable, at an assignment in a monitored statement, and that is where its level is looked up.

What is not detected, and what a warning cannot know:
- The analysis reads the text of the analog block. It does not evaluate a condition (but for an integer literal) nor the count of a loop, and a condition that depends on a parameter is taken to go either way. A variable that is assigned in every evaluation, but not on every path as defined above (`repeat (1) x = 0;`, or `if (c) x = 0;` followed by `if (!c) x = 0;`, or an `if` on a parameter that is always true for the values in use), counts as read before it is assigned. Without `-s` the warning is then `event_value_not_kept`, and compiling with `-s` does not repair that module; with `-s` there is no warning. Where a contribution reads the value of the event behind such an assignment, it is lost in both modes.
- A read in a loop that is in doubt (see the terms) counts for nothing: where the condition does not keep the first pass from reading, the variable is carried over, and no warning says so.
- `event_value_not_solved` looks at contribution statements that read the variable directly. A value that goes through another variable (`y = 2*x; I(out) <+ y;`), that only a condition reads (`if (x > 0.5) I(out) <+ ...`), that an indirect branch assignment or a `$strobe` reads, is not reported. Nor is one that a contribution reads through an analog operator: `x = 0; @(cross(...)) x = 1; V(out) <+ absdelay(x, 100n);` is 0 V at every timepoint, with `-s` and without, like every analog operator but `transition()` and `slew()` with `-s`.
- `event_value_not_solved` is not given where the value of the variable goes on into a variable that is read before it is assigned, or the value of such a variable that an event writes goes on into it, also where that one does not bring the value back (the order of the statements is not looked at: `x = k; @(cross(...)) begin k = 1; x = 1; end V(out) <+ x; k = 0;` clears `k` in every evaluation, shows 0 V at every timepoint and gets no warning).
- Through another variable, `event_value_not_kept` follows one assignment that reads the variable directly. A value that takes two assignments to the variable that should carry it (`b = a; keep = b;`), that gets there under a condition (`if (x > 0.5) latch = 1;`) or through an argument of a function is lost without `-s` and not reported.
- Where every read sees the event and none is a direct read of a contribution, one `$strobe` (or anything else that takes up a value) that reads the variable, or a variable that its value goes on into, turns `event_value_not_kept` off, unless another event sets the variable back: the compiler cannot tell a module that loses the value (`@(cross(...)) held = V(in); y = 2*held; if (y > 5) $strobe("high"); V(out) <+ y;`) from one that is written for the evaluation of the event. A flag that another event sets back with something else than the literal 0 (`@(timer(t2, per)) rst = off;` with a parameter `off`) is such a case.
- `event_value_not_solved` is given for `cross()` and `timer()` only. "The cross() function will not generate events for non-transient analyses, such as ac, dc, or noise analyses of SPICE (see 4.6.1), but the above() function can" (5.10.3.2), and `absdelta()` generates events "During initialization or dc sweep analysis" (5.10.3.4): the simulator solves such a point again with the statement, so its value is in that solution (measured in ngspice: `x = 0; @(above(V(in) - 0.5)) x = 1; I(out) <+ V(out) - x;` gives 1 V at an operating point with the input above the threshold, and 0 V behind a crossing in a transient). A named event can occur at such a point as well, where `above()` or `@(initial_step)` raises it. The statements of these events are not reported, also where they run in a transient only and the value is lost.
- An event control with `initial_step` or `final_step` in its list is not a monitored statement. Without `-s` its statement runs in every evaluation: `@(initial_step or cross(V(smpl) - 2.5, +1)) vout = V(in) > 2.5;`, the example of the standard (5.10.1), follows its input in every evaluation there and samples only with `-s`. No warning says so. With `-s`, a variable that such a statement sets and the block clears in every evaluation is not reported either.
- Without `-s`, an output variable that the analog block never reads (`@(cross(...)) tlast = $abstime;` with `tlast` only shown) loses the value and is not reported, although the simulator reads it after every evaluation. With `-s` it is kept.
- A variable that the block clears behind the event statement in every evaluation is taken for one that is meant for the evaluation of the event: no warning, also where an earlier read was meant to have the value in the next evaluation.
- A file in which a module instantiates another one is flattened as a text before it is compiled. Its warnings are those of the file as it was written, each once and at its place (see [Instantiations](#instantiations-port-connections-and-the-messages-of-a-file-that-has-one)). Before that, every warning of such a file named a place in the flattened text (`FILE__elaborated.va`, which is not written to disk), and a module that is instantiated was reported once on its own and once more per instance.

The cost: the analysis runs only for an analog block in which a monitored statement assigns a variable, looks at each statement twice, and its time grows with the size of the block (a loop is walked like the statement of an `if`, so the depth of loops does not matter). At every branch it copies what it knows of the variables that monitored statements assign and of those that their values go on into, so a block with thousands of such variables and thousands of branches takes about twice the time in the front end (measured on a generated module with 5000 variables, 714 of them assigned by an event, and 5000 `if` statements: 9.5 s in place of 4.6 s in a debug build).

Checked in ngspice, with and without `-s`, on 80 modules: for each one the compiler warns where the source says so and nowhere else, and it warns if and only if the value is lost in a transient (the output stays at the value it has without the event, or a `$strobe` never prints the value). The exceptions are the modules that show the limits above (no warning, and the value is lost: 10 of them with `-s`, two of which are the `reset` flag above that `-s` keeps, and 9 without) and the 2 that ngspice does not run (`absdelta()`, and a `@(final_step)` statement). Two further sets, 52 modules of an independent review and 24 of a last check, were compiled and simulated the same way: none gets a warning while its value arrives, in either mode.

Output variables that the statement of an event assigns
=======================================================
An output variable is a variable of the module with a `desc` or `units` attribute: "Module scope variables with a description or units attribute, or both, shall be known as output variables, and Verilog-AMS simulators shall provide access to their values" (Verilog-AMS 2023, 3.2.1). The compiler keeps no output variable from one evaluation to the next: with `-s` as well it starts every evaluation from its initial value. A compact model stays free of hidden state that way although it assigns some of its output variables only under a condition (BSIM-BULK and BSIM-CMG do).

A behavioural model uses an output variable for what an event measures: the sample of a sample and hold, the number of crossings, the time of the last one. The statement of an event runs only when the event occurs, so what it assigns is meant to last until the next occurrence. With `-s` an output variable that the statement of an event assigns is therefore kept like any other variable:

```
(* desc = "number of crossings" *) integer n;
(* desc = "sample", units = "V" *) real held;
(* desc = "time of the last crossing", units = "s" *) real tlast;
...
@(cross(V(in) - 0.5, +1)) begin n = n + 1; held = V(in); tlast = $abstime; end
V(out) <+ held;
```

`n` counts, `out` holds the sample, and the simulator shows the three values between the events. Before, `out` was 0 V at every time point and the simulator showed 0 for all three, with `-s` and without.

- The statement of every event counts: `cross`, `above`, `timer`, `absdelta`, a named event, `initial_step`, `final_step`, and a list of them. So `@(initial_step) v0 = V(in);` keeps `v0` for the rest of the analysis.
- An assignment anywhere in the statement counts (under an `if`, in a loop), and so does an `output` or `inout` argument of an analog function that the statement calls.
- Such a variable is hidden state under the conditions of every other variable: its value at the end of an evaluation can differ from its initial value, and something sees the value from the evaluation before. The simulator's reading of an output variable is something that sees it. An output variable that the block assigns again in every evaluation behind the statement of the event is not kept (nothing would be seen of it).
- Every other output variable is what it was: never hidden state, also if it is read before it is written (it then has its initial value) or written under a condition. None of the 40 model files of the compiler's integration tests (BSIM, PSP, HiSIM, HICUM, MEXTRAM, EKV and others) has other hidden state with `-s` than before. Treating every output variable like any other variable would give BSIM-BULK one hidden state and BSIM-CMG four, where they have none, and HICUM/L2 two more.
- Without `-s` nothing is kept, as before, and `event_value_not_kept` says so for a variable that the module reads.

Checked in ngspice: the values of the output variables of the module above as the simulator shows them (0.5 V, 4 crossings, 3.5 µs at the end of a run with crossings at 0.5, 1.5, 2.5 and 3.5 µs; 1 and 3 crossings at 1.2 and 3.2 µs), and the models of the two warnings.

Variables of a named block are no output variables
==================================================
"Units and descriptions specified for block-level variables shall be ignored by the simulator, but can be used for documentation purposes." (Verilog-AMS 2023, 3.2.1). A variable that is declared in a named block is no output variable, whatever its attributes are:

```
(* desc = "of the module", units = "A" *) real y;        // an output variable
analog begin
    ...
    begin : keeps
        (* desc = "passes of this instance" *) integer count;   // a variable like any other
        count = count + 1;
        ...
    end
end
```

Before, each such variable was an output variable of the module under its bare name. For a module with a `y` of its own and a `y` in each of two blocks, ngspice listed `y` three times and read the first one; `@n1[count]` gave the variable of the block. And the variable had the rules of an output variable in place of those of a variable: with `-s`, `count` above was 1 at every time point, where the same variable without the attribute counts the time points.

- The descriptor has the output variables of the module scope and no other. The attributes of a variable of a block are read and have no effect.
- With `-s` such a variable is hidden state under the conditions of every other variable. Without `-s` nothing changes for it.
- A module with attributes on the variables of its blocks and the same module without them give the same values.
- No model file of the compiler's integration tests declares such a variable.
- The Python bindings (`verilogae`) made the same test in the same way; it is corrected there as well (compiled, no test of its own here).

Tests: `output_vars_blocks` (the output variables of the descriptor and their values; the module with the attributes against the module without them, evaluation by evaluation, with `-s` and without) and `opvars_are_of_the_module` in `sim_back`. Checked in ngspice with `-s` and without: 140 checks in `local-probes/ngspice-ver_55/opvar-block` (what `show` lists, what `@n1[name]` reads, eight transient analyses of 68 to 200008 time points, from 1 mV to 1 kV and from 2 µs to 2 s).

Time integral with a reset
==========================
`idt(expr, ic, assert)` (Verilog-AMS 2023, 4.5.4) returns `ic` while `assert` is not zero, and after that `ic` plus the integral of `expr` since the reset. The LRM: "Returns the integral from t_a to t of x + c, where c is the value of ic at t_a, which is the time when assert was last nonzero or t_0 if assert was never nonzero", and "idt() returns the initial conditions during DC and IC analyses, and whenever assert is nonzero".
```verilog
V(out) <+ idt(V(in), 0.25, V(rst) > 0.5);    // reset by a signal

integer reset;                               // the ramp generator of the LRM: reset by an event
analog begin
    reset = 0;
    @(timer(1, 1))
        reset = 1;
    V(out) <+ idt(1.0, 0, reset);
end
```
How it is compiled:
- The unknown of the call is a running integral that a reset does not set back: it integrates `expr` while the result is not held, and 0 while it is held. So nothing that the simulator integrates jumps when a reset begins or ends, and `expr` is not evaluated while the result is held.
- An argument with an analog operator in it is the exception: it is evaluated in every evaluation, because the operator keeps a state or an equation (4.5.15: "It is important to ensure that all analog operators are evaluated every iteration of a simulation to ensure that the internal state is maintained"). That holds for each of the three arguments and for `ddt`, `idt`, `idtmod`, `absdelay`, `transition`, `slew`, `last_crossing`, the Laplace filters and `$limit`. The module is then the same as with that argument assigned to a variable first; its value is still used only where the argument counts.
- Each call site keeps one value of hidden state, the offset, which is 0 after initialization. The result is held while `assert` is not zero, and in an analysis that does not integrate (operating point, DC sweep, the initial condition of a transient). An evaluation in which the result is held returns `ic` and writes `unknown - ic` as the new offset. Any other evaluation returns `unknown - offset`, with the offset of the last accepted timepoint, and leaves the offset as it is.

What follows from that:
- During a reset the result is `ic` at every timepoint: an `ic` that moves is followed. After the reset the result is the value that `ic` had at the last accepted timepoint with `assert` nonzero, plus the integral since the reset. With an `assert` that is never nonzero the result is that of `idt(expr, ic)`.
- What `expr` is during a reset does not count ("idt() returns the initial conditions ... whenever assert is nonzero"), so it may be anything there, also not finite. `idt(1e6/V(a), 0.25, V(rst) > 0.5)` with `V(a) = 0` during the reset, and an integrand of 1e18 for 0.6 us during the reset, give `ic` during the reset and `ic` plus the integral behind it, in ngspice and in VACASK. The unknown stands still during a reset (to 3e-16 V per timepoint in the test runs, with the trapezoidal rule and with backward Euler; for Gear's method see below): over a run it moves by what is integrated between the resets. One case moved it: a reset that begins while the result is within the simulator's tolerance of `ic` (the integral since the last reset is back at 0 there). The simulator then accepts the solution of an iteration that was not held yet, and the unknown moved in the first step of the reset, by 1e-5 V in ngspice and 2e-5 V in VACASK with reltol 1e-3. The result is `ic` at these timepoints all the same.
- A reset that a signal ends (`V(rst) > 0.5`): the simulator sees `assert` at its timepoints only. Between the last timepoint at which `assert` is nonzero and the next one the integrand goes from 0 to `expr`, so that step counts half with the trapezoidal rule and whole with backward Euler: the integration starts in the middle of the step in which `assert` became zero, or at its beginning. In the test runs it was the middle in ngspice (all 278 resets that show it) and the middle or the beginning in VACASK (86 and 182, the beginning where the reset ended in the second step behind a breakpoint of a source). The instant at which `assert` became zero lies somewhere in that step, and the simulator has not resolved it any finer. On an edge of 1 ns the step was 0.35 ns in ngspice and 0.25 ns in VACASK, half of it 0.175 mV and 0.125 mV at 1e6 V/s. A shorter step there (a steeper edge, a step ceiling) narrows it; a reset that an event ends has a timepoint of its own.
- With Gear's method (`option method=gear` in ngspice, `tran_method="gear2"` in VACASK) a step takes the two timepoints before it. The unknown therefore comes to rest over the first steps of a reset instead of standing still at once: each step moves it by `r^2/(1 + 2r)` of the step before, `r` being the ratio of the two step lengths (1/3 with equal steps). In the test runs that was up to 2.2 mV in the first step between two held timepoints (step 20 ns, 1e6 V/s) and 21 steps until it was below 1e-12 V; a step of order 1, as behind a breakpoint of a source, stops it at once. For the same reason each of the first timepoints behind a release has a start of its own inside the step in which the reset ended: 1/3 of the step behind the last held timepoint for the first one with equal steps, towards 1/2 for the later ones (measured with reltol 1e-6: the first one at 0.11 to 0.39 of the step in ngspice and at 0 to 0.40 in VACASK, the last one before the next reset at 0.20 to 0.52 and at 0 to 0.55). The result is `ic` at every held timepoint.
- The reset can come from a signal (`V(rst) > 0.5`) or from an event. For an event it is enough that its statement sets `assert` for one evaluation, as in the ramp generator: that evaluation writes the offset and `accept()` keeps it. In ngspice (the build that schedules the events of OSDI 0.5) the statement of an event runs in one more evaluation after the timepoint of the event is solved. So there the solution at the timepoint of the event still shows the value before the reset, and every later timepoint the value after it: in the test run (`tran 0.1 5.5`) the ramp generator above is at 1 V at t = 1 s and at 10 uV at the next timepoint, 10 us later. That next timepoint lies 1e-4 times the smallest of the print step, the step ceiling and 1/50 of the stop time behind the event (measured from 5e-16 s to 1.1e-5 s).
- A reset that an event statement ends (an `integer` that one event sets and another one clears, which needs `-s`): the evaluation that runs the statement, at the timepoint of the event, is the first one that is not held. With a constant `ic` the integration starts at the time of the event: with a constant integrand the result was right to 8e-14 V at 1 V (2e-11 V at 1500 V) in the test runs, where the step before the event was 4.6 ps to 93 ms. For an `ic` that moves see the limits.
- The offset needs a simulator that keeps hidden state, that is one that calls `accept()` at every accepted timepoint. It is kept without `-s` as well: a module with an `idt(expr, ic, assert)` has `MODULEFLAG_HIDDEN_STATE` set also when it is compiled as a compact model (beside `MODULEFLAG_COMPACT`; the offsets are then its only hidden state). With `-s`, `--dump-hs` lists one `idt offset #i` for each call site (in an analog for-loop on a genvar one for each pass). If `accept()` is not called after an evaluation, the offset that the evaluation wrote is lost.
- A simulator that never calls `accept()` (ngspice 54, for example) therefore loses every reset when it ends: the result is `ic` while `assert` is nonzero, and when the reset ends it goes on from the value it had before the reset (the offset stays 0, and the unknown has not moved during the reset). The module cannot repair that, and it says so through `osdi_log` at `LOG_LVL_WARN`, once per module (as for events that are not scheduled). It finds it out from the times of its evaluations: a simulator that calls `accept()` gets to a time later than every time before at most once between two calls, because a rejected timepoint is tried again at an earlier time. The second such evaluation without an `accept()` in between gives the message, which contains the module name and the words `does not call accept()`:
```
module 'm': this simulator does not call accept(), so the module keeps nothing from one time point to the next; idt(expr, ic, assert) goes on from the value it had before the reset when a reset ends
```
- Both ngspice and VACASK accept the solution of an iteration when the next iteration changes it by less than their tolerance. The first timepoint after a reset can therefore still show `ic` when what the first iteration that is not held changes is smaller than that tolerance, which is half a step of the integral with the trapezoidal rule (two thirds with Gear's method, a whole step with backward Euler). The step behind it then counts half: the integration starts one and a half steps behind the last held timepoint (one and a third in ngspice with Gear's method, one step with backward Euler). With reltol 1e-3 and an output of 0.25 V (tolerance 0.25 mV) that was 0.525 mV in ngspice and 0.375 mV in VACASK at 1e6 V/s, on the steps of 0.35 ns and 0.25 ns above, where half a step is 0.175 mV and 0.125 mV; with reltol 1e-6 it is the half step above.
- A tolerance or a nature as fourth argument is accepted and not used.

Limits:
- The unknown is never taken back to `ic`. It grows by what is integrated between two resets, that is by one swing of the output per reset, and the result is the difference of two numbers of that size (as for `idtmod`, whose unknown grows by the modulus with every period).
- The reference of the unknown. A simulator that takes a tolerance from the size of what a module stores loosens it as the unknown grows. ngspice takes the tolerance of the truncation error from the stored value (`reltol * max(|q|, chgtol) / step`), which here is the unknown: the larger the unknown, the longer the steps. The module therefore tells the simulator which part of the stored value means nothing. A module with an `idt(expr, ic, assert)` or an `idtmod` has `MODULEFLAG_REACT_REF` (32) set and one more member at the end of its descriptor, `react_ref_off`: an array with one entry for every node, the offset in the instance data of a double `r`, the reference of that node, or `UINT32_MAX`. Only the node of the unknown of such a call has an entry; a module without one has the flag clear and the member `NULL`.
  - `r` is the offset as the evaluation leaves it for `idt(expr, ic, assert)` (`unknown - ic` while the result is held, the offset of the last accepted timepoint otherwise) and the unknown minus what the call returns for `idtmod`. The stored value `q` of the node is the unknown, so `q - r` is the result of the call in every evaluation, to the rounding of `q`.
  - `eval()` writes `r` exactly where it writes `q` (with `CALC_REACT_RESIDUAL`), so the two always belong to the same evaluation. `accept()` does not touch it, the module never reads it, and writing it advances no state. It is a slot of its own: the pending copy of the offset holds the same number, but every evaluation writes that one and it is state that `accept()` handles. The one exception is an `r` that is the unknown itself (`idt(expr, 0, assert)` with an `assert` that is always nonzero, whose result is 0): there `q` and `r` are one double, and the entry is the offset of the reactive residual. An entry is the offset of a double member of the instance data, like the offsets of the residuals: aligned as they are, and inside the instance data.
  - `r` belongs to one evaluation and not to a timepoint. While the result is held it follows the unknown from one iteration to the next. For `idtmod` it moves by the modulus wherever the unknown passes a wrap, with no reset and no event, between two iterations as between two timepoints: `q` is continuous and `q - r` is a sawtooth. A simulator has to take `r` from the evaluation that gave `q`.
  - A simulator must take its tolerances from `q - r` in place of `q` (and from `unknown - r` in place of the unknown), and keep the tolerance of `q` above the rounding of `q`, about `1e-12 |q|` (and a tolerance of the unknown above the rounding of the unknown: below it an iteration could only pass by repeating bit for bit). `q` itself, its differences between timepoints, its derivative and the equations stay as they are, so a simulator that ignores the member solves what it solved before with the tolerances it had before. The contract is in the header (`openvaf/osdi/header/osdi_0_5.h`, "Reference of a stored quantity").
  - The two floors are not one number. The floor of `q` bounds a tolerance of the truncation error and the floor of the unknown a tolerance of the iteration, and the iteration needs the smaller one. The ngspice fork keeps the tolerance of `q` above `1e-12 |q|` and the tolerance of the unknown above `1e-14 |unknown|`: with `1e-12` for the unknown a cubic follower whose unknown was at 1e10 beside a result of 1 to 2 had 3.7 times the rms error it has with a small unknown, with `1e-14` 1.06 times (measured in the ngspice fork; its test `tests/osdi/idtref-conv-floor.cmd` holds the floor from both sides).
  - The ngspice fork uses the reference (branch `ver_55`: `89500cbc3` the truncation error from `q - r`, `2a2824e9f` the checks when a library is loaded, `bc913351a` and `c8c28e7ad` the convergence test of the unknown from `unknown - r` in a transient). VACASK does not use it.
  - Measured with it, on the leaky integrator of the next item at reltol 1e-6: an rms error of 0.21 mV in periods 10 to 20 (1026 timepoints per period), 0.21 mV after 1000 resets (1000 timepoints) and 0.21 mV after 10000 resets (996 timepoints), where the same integrator without a reset has 0.22 mV (972 timepoints). With the default reltol of 1e-3: 28 mV in periods 10 to 20 (133 timepoints) and after 10000 resets (127 timepoints). Of the 23 checks of the long-run tests that a simulator without the reference fails, it passes 23, with a compiler run with `-s` and without.
  - What it costs is timepoints where there were too few. Over the 77 runs of those tests ngspice took 1.8 times the timepoints and the iterations it took without the reference; 33 of the runs have the same counts as before, and the most is added where the most was lost (the leaky integrator after 10000 resets: 15 times the timepoints; the phase accumulator below over 1e5 cycles: 66 times).
- A simulator that does not use the reference (VACASK, and ngspice before that change) loses accuracy over a long run when the integrand moves. With a constant integrand that does not matter. With one that moves the error grows with the number of resets: a leaky integrator of a 2 MHz sine (`idt((V(in) - V(out))/tau, 0, V(rst) > 0.5)`, tau 0.1 us, a reset of 0.1 us every 10 us, reltol 1e-6), whose unknown grows by 0.76 V per reset, had an rms error of 1.1 mV in periods 10 to 20 (466 timepoints per period), 17 mV in periods 990 to 1000 (141 timepoints) and 0.15 V in periods 2990 to 3000 (53 timepoints). After 10000 resets it was 0.16 V with 37 timepoints per period, fewer than two per cycle of the sine. With the default reltol of 1e-3 the loss is there from the first resets on: 0.13 V in periods 10 to 20 (40 timepoints per period) and 0.14 V in periods 990 to 1000 (26 timepoints), where the same integrator without a reset has 0.03 V (100 timepoints per 10 us). VACASK does the same once reltol asks for more than the fewest timepoints it takes here (184 per period): with reltol 1e-6 the error was 0.33 mV in periods 10 to 20 (1017 timepoints per period), 7.9 mV in periods 990 to 1000 (223 timepoints) and 8.5 mV in periods 9990 to 10000 (184 timepoints), against 0.06 mV without a reset; with reltol 1e-3 it is 8.5 mV from the start.
  - A step ceiling in the `tran` command bounds it, and the accuracy is then that of the ceiling: with 25 ns the error in ngspice was 1.2 mV in periods 10 to 20 and 1.4 mV in periods 990 to 1000 and in periods 9990 to 10000.
  - `idtmod` loses it the same way, which is why it has a reference too. A phase accumulator (`idtmod(f0*V(in), 0, 1)`, 1 MHz modulated by 0.5 at 100 kHz, the unknown growing by 1 with every cycle, reltol 1e-6, no step ceiling) had in ngspice an rms phase error of 1.8e-3 cycles in the first 20 cycles (38 timepoints per 10 cycles), 0.11 cycles after 1000 cycles (7 timepoints) and 0.19 cycles after 1e5 cycles (1 timepoint), and in VACASK 4.8e-4 cycles (94 timepoints), 1.0e-2 cycles after 1000 cycles (48 timepoints) and 1.4e-2 cycles after 1e5. With a step ceiling of 25 ns the error in ngspice was 1.9e-5 cycles at the start and after 1e4 cycles, and 3.8e-5 cycles after 1e5 cycles (the rounding of the unknown, summed over 4e6 steps).
- What the reference does not remove:
  - Cancellation. The result is the difference of two numbers of the size of the unknown, so it carries the rounding of the unknown: after 10500 periods of a ramp generator of 1 V, where the unknown is at 10500 V, the result was right to 7e-11 V, and after 1e5 periods to 6e-10 V, about 6e-15 V per reset. (With a step ceiling of 50 ns: 5e-13 V after 100 resets, 1.4e-12 V after 1000, 4.6e-11 V after 1e4, 1.8e-10 V after 1e5 and 3.9e-9 V after 1e6.)
  - With an integration of order 1 and with Gear's method the simulator forms the derivative of the stored value as `ag0*q0 + ag1*q1`, the difference of two numbers of the size of the unknown, which leaves an absolute error of about `eps * |unknown|` in the result.
  - `cross()` and `above()` of the result see it in steps of one ulp of the unknown, so an `expr_tol` below one ulp of the unknown can never be met.
  - The convergence test of the iteration, in a simulator that does not take that from the reference as well. A simulator accepts an iteration when the unknown of the integral changes by less than `reltol` times its size, which is `reltol * |unknown|` and not `reltol * |result|`. That shows only where no other unknown sees the result at its own size: a fast cubic follower whose only other unknown is a node in units of 1e-7 (below the absolute tolerance of a voltage; Gear's method, default reltol, a step ceiling of 25 ns) had an rms error of 1.2e-3 in periods 1 to 5 and 1.2e-2 from period 995 on, where the unknown is at 1000, against 1.1e-3 without a reset. With the result on a node of its own size (`V(out) <+ idt(...)`) the error stayed at 1.2e-3. A simulator that takes the tolerance of that test from `unknown - r` removes it: the ngspice fork does so in a transient, and the follower then has 1.16e-3 in periods 1 to 5, from period 995 on and from period 9995 on. VACASK does not.
  - `snsave` and `snload` of ngspice keep the state vectors and no instance data: the offset is lost when a snapshot is loaded.
  - The floor is a tolerance too. Where the result is smaller than `1e-12 / reltol` times the unknown, the tolerance of `q` is the floor, that is, it is taken from the unknown again: with reltol 1e-6 wherever the result is below 1e-6 of the unknown. The same holds for the floor of the convergence test: with `1e-14` and reltol 1e-6, wherever the result is below 1e-8 of the unknown.
  - A very large unknown with the result on a node of its own. The node of the result has an absolute tolerance of its own (1 uV for a voltage), and the result is right to a few ulp of the unknown only. Where one ulp of the unknown is larger than that tolerance, the node cannot settle to it. A hold (`V(out) <+ idt(V(in), 0, V(rst) > 0.5)`, ten periods of a pulse that raises the result to 1 V and a reset) ran in ngspice with about 800 timepoints while the unknown was at 1e4 to 1e10, and behind each reset the result was within 1e-11 V of 0 at 1e4, 8e-7 V at 1e9 and 6e-6 V at 1e10 (three ulp). At 1e11 it took 86578 timepoints and one of the ten pulses was missing from the result; at 1e13 three were. An unknown of that size takes 1e11 resets of a swing of 1 V, or an integrand of that size: none of the tests here reaches it by resets.
  - The phase of a long run of `idtmod`. The reference gives a late cycle the timepoints of an early one; it does not take back what the phase has gathered, because a phase is never reset. The ngspice fork kept 80 to 86 timepoints per 10 cycles and an error of 2.4e-4 to 2.6e-4 cycles about its mean from the first 20 cycles to 1e5 cycles of the phase accumulator above (reltol 1e-6, no step ceiling), while the phase itself was off by 3.7e-3 cycles after 1000 cycles, 5.4e-2 after 1e4 and 0.46 after 1e5. A step ceiling bounds that: with 25 ns the rms phase error was 1.9e-5 cycles up to 1e4 cycles and 3.8e-5 after 1e5, with the reference and without it.
  - VACASK does not use the reference; there a step ceiling stays the remedy. It was measured for `idtmod` only: with 25 ns the phase accumulator had an error of 1.2e-5 cycles about its mean after 1000 and after 1e4 cycles, as in the first 20 cycles, and an rms phase error of 1.8e-4 cycles, nearly all of it a constant offset, after 1000 and after 1e4 cycles alike (2.0e-5 in the first 20 cycles; reltol 1e-3 and 1e-6 give the same numbers), against 1.0e-2 and 1.4e-2 cycles without the ceiling. Where that offset comes from is not established. `idt(expr, ic, assert)` with a step ceiling was not measured in VACASK.
- A reset that an event statement ends, with an `ic` that moves: the value of `ic` is the one of the accepted timepoint before the timepoint of the event, and not the one at the event. The evaluation that runs the statement is not held and writes the offset of that timepoint back, over the one that the solution at the event had written. With `V(c)` rising by 0.25 V per us and a step of 18.5 ns before the event the result was 4.6 mV low behind the reset. Let the statement that ends the reset assert it for its own evaluation: `last = 0; @(timer(t2)) begin rst = 0; last = 1; end ... idt(x, V(c), rst || last)` takes `V(c)` at the event (to 2e-14 V).
- A reset must not be taken away by its own effect within the same timepoint. `V(out) <+ idt(V(in), 0, V(out) > 1.0)` has no solution where the output passes 1 V: held, the output is 0, so it is not held. Both simulators stop there ("Timestep too small"), also when the reset comes back through a comparator without hysteresis. Use an event (`@(cross(V(out) - 1.0, +1)) reset = 1;`, as the ramp generator does with `timer()`), or a comparator with hysteresis.
- In ngspice a timepoint inside a reset can show a result that is off by less than the convergence tolerance (`reltol |ic| + vntol`) in place of `ic` itself. ngspice reports the solution that the module was last evaluated on, and accepts it when the next iteration changes it by less than the tolerance. Where a step that went beyond the end of the reset is rejected for its truncation error, the first iteration of the shorter step starts from the rejected solution, with the reset off (ngspice goes back to the last accepted solution only after a step that did not converge). With the reference in use the steps at the end of a reset are much shorter and some of them are rejected, which is where it showed: one timepoint of 552 inside a reset at 2.9e-8 V (vntol 1 uV, half a step of 58 ps of the integrand) in one of the tests, none with `vntol=1e-12` and none with `trtol=1e9`, which rejects no step. The timepoints of a reset in VACASK showed `ic` to 1e-9 in every test.
- An argument with an analog operator in it is evaluated in every evaluation, so what the operator gets while the argument does not count matters: `idt(ddt(1e-6/V(a)), 0.25, V(rst) > 0.5)` with `V(a)` falling to 0 during the reset stops both simulators where `V(a)` reaches 0 ("Timestep too small"). A term beside the operator may be anything there: `idt(ddt(V(in)) + 1e6/V(a), 0.25, V(rst) > 0.5)` was right to 4e-14 V.
- The integrals without a reset, `idt(expr)`, `idt(expr, ic)` and `idtmod`: `expr` is evaluated only while the analysis integrates and `ic` only while it does not. An argument that has an analog operator in it is evaluated in every evaluation, as in the form with a reset: `idt(idt(x, 0.5), 0.25)`, `idt(absdelay(x, td), 0.25)` and `idt(laplace_nd(...), 0.25)` have their operating point, 0.25. They had none at first (singular matrix: the inner operator had no equation there) and the inner operator had to be assigned to a variable, `y = idt(x, 0.5); V(out) <+ idt(y, 0.25);`, which is right as it was (see [Noise models made by a generator](#noise-models-made-by-a-generator)).
- In a transient without an operating point (`tran ... uic` in ngspice, `icmode="uic"` in VACASK) the integral starts from 0 and not from `ic`, with and without a reset, and is right from the first reset on. One case differs: in ngspice the form with a reset starts from `ic` as it is in the first evaluation, which is right for a constant, while a node voltage is 0 there unless `.ic` sets it.
- Harmonic balance in VACASK refuses a circuit that has a module with hidden state ("uses unsupported features: hidden state"; PSS has the same test). That includes a module compiled without `-s` that has an `idt(expr, ic, assert)`, also if the reset is never active.
- Small-signal analysis in VACASK gives no response for `idt` with an initial condition, with and without a reset. In ngspice the response to `expr` is 1/(jw) while the reset is not active and 0 while it is; the response to `ic` is 1 while the reset is active (the result is `ic`) and 0 while it is not. Noise follows the response to `expr`. A noise source written inside `expr` (`idt(V(in) + white_noise(4e-12), ...)`) gives no output noise in ngspice, with and without a reset.

Checked in ngspice (reset by a signal, by `timer()` and by `cross()`; operating point, DC sweep, small signal, transient) and in VACASK, which does not schedule events (reset by a signal, transient), with and without `-s`, with the trapezoidal rule, Gear's method and backward Euler. The warning was checked in ngspice 54.

Analog for-loops with a genvar
==============================
A genvar (Verilog-AMS 2023, 3.5) is the index of an analog for-loop (5.9.3). The loop builds structure: it walks over the bits of a bus, and its statement may hold analog operators and event functions.
```verilog
`ifndef W
`define W 4
`endif
module rcline(a, n);
    inout a;
    inout [0:`W-1] n;
    electrical a;
    electrical [0:`W-1] n;
    parameter real r = 1k, c = 10p;
    genvar i;
    analog begin
        I(a, n[0]) <+ V(a, n[0])/r;
        for (i = 0; i < `W; i = i + 1) begin
            I(n[i]) <+ ddt(c*(i + 1)*V(n[i]));
            if (i < `W - 1)
                I(n[i], n[i+1]) <+ V(n[i], n[i+1])/r;
        end
    end
endmodule
```
The limit that OSDI sets: a module is compiled once, its nodes are fixed in the descriptor, and parameters get their values in the simulator. So everything a loop needs is known when the module is compiled: the bounds of a loop and the range of a bus are made of integer literals, genvars and integer operators. A macro can set them, in the source (`` `define W 4 ``) or on the command line (`-D W=6`). A parameter cannot: the examples of the LRM with `parameter integer width`, `input [0:width-1] in` and `for (i = width - 1; ...)` do not compile as written, with the width as a macro they do.

The language:
- `genvar i, j;` as a module item declares genvars. A name that is a genvar and something else in the module is an error (`'i' was already declared in this scope`); a bus and an array variable of that name count as well. A genvar is declared above the loops that use it.
- A `for` whose initialization assigns a genvar is an analog for-loop. It is unrolled when the module is compiled: the statement is compiled once per pass, the genvar standing for its value. After that nothing of the loop is left: the module is the one with the passes written out by hand, and it compiles to the same library. So an analog operator has its own state in every pass, and an event function has its own row in the events table, with the arguments of that pass.
- A genvar expression is made of integer literals, genvars, parentheses and the integer operators of the language (`+ - * / %`, `<< >>`, `& | ^ ~^ ~`, the comparisons, `! && ||`, `?:`), in the integer arithmetic of Verilog: 32 bit, a division rounds towards zero, `>>` shifts zeros in. An overflow, a division by zero and a shift by less than 0 or more than 31 bits are errors. `**` is not among them (its result is a real). Of `&&`, `||` and `?:` only the side that decides is calculated.
- The head of the loop is `for (g = e1; e2; g = e3)` with genvar expressions. Both assignments name the same genvar and `e1` does not name it. A parameter, a variable, a real or a function call in the head is an error that names it; for a parameter it says that its value is not known when the module is compiled.
- In the statement of the loop a genvar is an integer constant, and every expression that is a genvar expression is replaced by its value, the index of a bus (`n[i+1]`) in particular.
- An `if` in the statement of the loop whose condition is a genvar expression is decided when the module is compiled, and the branch that is not taken is not compiled: an index that is out of range there is no error (`n[i+1]` above). An `if` whose condition mixes a genvar with anything else (a parameter, a variable, a voltage) stays an ordinary `if`, in which the genvar is a constant.
- The range of a bus (`[msb:lsb]` of a net or port) and the index of a bit outside a loop take the same expressions without genvars (``[0:`W-1]``, `[2*2-1:0]`, ``n[`W-1]``). A parameter there is an error.
- Loops nest, each on a genvar of its own; the bounds of an inner loop may use the genvar of an outer one. A variable that is declared in a named block of the statement is one variable, shared by all passes, as it is in a loop at run time.
- A module with such loops can be instantiated in another module. A bit of a bus port that a genvar or a constant expression selects (`n[i+1]`, ``n[`W-1]``) is the bit of the bus that the instance connects to the port, as a bit that an integer literal selects is: of a whole bus, of a part of a bus in either direction (`line x1(p, q[5:3]);`), or one net at every bit (`line x1(p, {g, g, g});`). The exception is a bus port that an instance leaves open: there a bit is selected by an integer literal only, and any other index is an error that names the port and the instance, unless the port is a terminal of a vector branch of its module (see *In an instance* in [Vector branches](#vector-branches)).
- One loop makes at most 10 000 passes. The passes of a loop that stands in another loop are counted over all passes of the outer loop. The compiler counts the passes before it compiles one, so a loop that is too long is refused at once.
- Errors, each naming the genvar and the cause: an assignment to a genvar anywhere but in the head of its loop; a genvar that is read outside a loop on it; a head that starts one genvar and steps another; nested loops on the same genvar; a value of the genvar that comes a second time (such a loop would not end); more than 10 000 passes of one loop.
- A `for` on an integer variable is what it was: a loop at run time, and an analog operator or an event function in it is an error.
- `genvar` is the reserved word it was. It starts a declaration only as a module item in front of a name.

Not supported: `generate` regions, loop and conditional generate constructs, parameters in the bounds of a loop or in the range of a bus. The range of an array of instances takes integer literals only. In an instance that leaves a bus port open, a bit of that port is selected by an integer literal only (the instance is flattened as text before loops are unrolled, and an open port has no bus behind it), unless the port is a terminal of a vector branch of its module: such a port is a bus of the instance.

`-D NAME=VALUE` on the command line gives the macro `NAME` the text `VALUE`, as `` `define NAME VALUE `` in front of the source does; `-D NAME` defines a macro without a text. A source that guards its default with `` `ifndef NAME `` keeps the value of the command line.

Arrays of variables
===================
"Arrays of integers can be declared using a range which defines the upper and lower indices of the array. Both indices shall be constant expressions and shall evaluate to a positive integer, a negative integer, or zero (0)." (Verilog-AMS 2023, 3.2, with the examples `integer a[1:64];` and `real gain_factor[1:30];`). An element is read and assigned as `variable_identifier [ analog_expression ]` (Syntax 5-7).
```verilog
module fir(in, out);
    input in;
    output out;
    electrical in, out;
    parameter real period = 1u from (0:inf);
    parameter integer taps = 4 from [1:8];
    real z[0:7];
    real y;
    integer i;
    analog begin
        @(timer(0, period)) begin
            for (i = 7; i > 0; i = i - 1)
                z[i] = z[i-1];
            z[0] = V(in);
            y = 0;
            for (i = 0; i < taps; i = i + 1)
                y = y + z[i];
            y = y/taps;
        end
        V(out) <+ transition(y, 0, period/10);
    end
endmodule
```
An array is taken apart when the module is compiled: every element is a variable of its own, and nothing behind the declarations knows of an array. So a module with arrays whose indices are constant is the module with the elements written out as single variables, and it compiles to the same descriptor and the same numbers.

The language:
- `real x[0:7];`, `integer n[-1:1];`, `string s[0:1];` declare arrays, among single variables in one declaration as well (`integer n[1:4], k;`). The range is `[left:right]`, ascending or descending, with negative bounds if wanted. An array is declared wherever a variable is: in a module, in a named block, in an analog function.
- The bounds are made of integer literals and integer operators, as the range of a bus is (``[0:`N-1]``): the variables of a module are fixed when it is compiled, so a macro can set a bound and a parameter cannot (`the range of an array variable is not a constant expression`).
- An initial value is an assignment pattern with one value per element, in the order of the range from its left bound to its right one (4.2.14): `real g[0:2] = '{1.0, 2.0, 4.0};`, and `real w[3:1] = '{a, b, c};` gives `w[3]` the value `a`. The values are constant expressions as for a single variable. Without a pattern every element starts at 0, a string at the empty string.
- `x[i]` with an index that is known when the module is compiled (integer literals, integer operators, a genvar in its loop) is the variable of that element. An index outside of the range is an error (`array index out of range`).
- `x[i]` with any other index selects the element when the module runs: the variable of a `for` loop, a parameter, any integer expression. A real index is an error, as it is in Verilog. The derivative of what is read passes through the element.
- An index that is outside of the range when the module runs reads 0 (the empty string) and assigns nothing. The standard is silent here; it says that its array assignments "are a subset of the requirements of IEEE Std 1800 SystemVerilog" (5.7), and this is what IEEE Std 1800 gives for a fixed-size array.
- An assignment `x[i] = value;` computes the index and the value first and changes one element then: `n[n[0]] = 1;` with `n[0]` being 0 sets `n[0]` only.
- An array is assigned as a whole from an assignment pattern or from another array (4.2.14 and 5.7, with the examples `measurements = '{a,b,c};` and `A = B;`). The elements get the values by their place in the range, from the left bound to the right one, whatever the bounds are: with `real x[0:2], y[3:1];` the assignment `y = x;` gives `y[3]` the value of `x[0]`. Every value is read before an element changes: `x = '{x[1], x[0]};` exchanges the two, and `z = '{V(in), z[0], z[1], z[2]};` shifts a delay line of four samples. A value of a pattern is converted like a value that is assigned to the element. The other array is an array variable or an array parameter that is compatible: "The element types of source and target shall be equivalent." and "Every dimension of the source array shall have the same number of elements as the target array." (5.7). So an integer array is not assigned to a real one (`an array of real elements is assigned an array of integer elements`); a pattern of its elements is. An array parameter is not assigned.
- A list of values can stand several times in an assignment pattern: `'{8{0.0}}` is eight zeros and `'{3{1, 2}}` is 1, 2, 1, 2, 1, 2 ("'{ constant_expression { expression { , expression } } }", Syntax 4-2, with the example `parameter real data2[0:4] = '{ 5{0.0} };`). This holds wherever a pattern stands: in the initial value of an array variable, in the default of an array parameter, on the right of an assignment to an array and in the coefficients of a Laplace filter. The count is a positive integer that is known when the module is compiled, like the bounds of the array: integer literals, integer operators, a macro, a genvar in its loop; a parameter is refused (`the replication count of an assignment pattern is not a positive integer constant`). A value of the list is evaluated once, however often it stands ("the operands shall be evaluated exactly once", 4.2.13): `'{3{ddt(q)}}` holds one `ddt`. The replication is the whole pattern; a pattern is not a mix of values and a replication.
- An element is a variable in every respect: it can be an `output` or `inout` argument of an analog function (the index is that of the call) and the seed of a random function. With `-s` an element that is read before it is assigned keeps its value from one evaluation to the next, each element on its own; the delay line above is kept that way. The lints about a value from an event statement name the array, once.
- What it costs when the module runs: reading with a run-time index is a binary search among the elements, and assigning asks every element in turn whether the index is its own. A loop over all n elements on an integer variable therefore does work that grows with n*n when it assigns; a loop on a genvar has constant indices and costs nothing of that.
- How large an array can be: 100 000 elements, and 2048 elements if an element of it is read or assigned with a run-time index (`an array with 5000 elements is used with an index that is not a constant: the limit is 2048`). With constant indices, with a genvar and as a whole (`x = '{...};`, `x = y;`) the larger array is accepted. The reason is the code generator: every element is a value of its own, and the time and memory that LLVM needs for thousands of values that are in use at once grow with the square of their number. Measured (LLVM 21, the machine of the tests) for a delay line that a loop shifts in the statement of an event, compiled with `-s`: 512, 1024 and 2048 elements take 1.5 s, 6 s and 23 s, and 0.3 GB, 0.5 GB and 1.2 GB; with 4096 elements 6 GB were not enough. An array of 100 000 elements with constant indices compiles in 5 s. Up to some hundred elements none of this is noticed.
- `real [0:7] x;`, with the range in front of the names, is not in the standard. It was accepted before and declares the same array.
- A name that is an array and something else in its scope is declared twice (`'x' was already declared in this scope`). The name of an array without an index is no value (`'x' requires a bit-select [i]`).

More than one range (3.2: `integer flag_array[0:8][0:3];`, `real vtable[0:16][0:7][0:64];`; the example of 3.4.8):
```verilog
parameter real c[0:2][0:2] = '{'{0.0, 0.2, 0.2}, '{0.2, 0.0, 0.2}, '{0.2, 0.2, 0.0}};
real distort[0:2][0:2] = '{3{'{3{0.0}}}};
...
for (ii = 0; ii <= 2; ii = ii + 1)
    for (jj = 0; jj <= 2; jj = jj + 1)
        distort[ii][jj] = c[ii][jj]*in_val[jj];
```
- An array has as many ranges as wanted, each with its own bounds, ascending or descending: `real m[0:1][0:2];`, `integer n[2:1][-1:1];`, `string names[0:2][0:1];`, in every place where an array can be declared, for variables and for parameters. Everything above holds for the array as a whole, the limits included: they count all elements (`real t[0:99][0:999];` has 100 000).
- An element has one index for each range, `m[i][j]`, each a constant or known only when the module runs, in any mix. Fewer or more indices are an error (`'m' has 2 ranges and is used with 1 index`): a part of such an array (a row, `m[0]`) is not supported.
- A pattern for the array is a pattern of patterns, one for each element of the first range: `'{'{1.0, 2.0, 3.0}, '{4.0, 5.0, 6.0}}` for `real m[0:1][0:2];`. A list can stand several times in each of them: `'{2{'{3{0.0}}}}`, and its values are evaluated once. A pattern with other numbers of values is an error that names the range (`a pattern for the second range of an array with 2 ranges has 2 values for 3 elements`).
- The values of a pattern or of a concatenation have one type. Integers beside reals are reals; a number beside a string is an error (`type mismatch: expected real but found string`, with the value that the expected type comes from). Before, such a list (`'{1.0, "b"}` as an argument of `laplace_nd`) ended the compiler with an internal error.
- The elements stand in the order of the pattern: the last index runs first (`m[0][0]`, `m[0][1]`, `m[0][2]`, `m[1][0]`, ...), every range from its left bound to its right one.
- An index that is outside of its range when the module runs reads 0 and assigns nothing, for each range on its own: `m[0][3]` is no element of `real m[0:1][0:2];`, it is not `m[1][0]`.
- A whole array is assigned from a pattern of patterns or from another array whose ranges have the same numbers of elements, whatever their bounds are: "Every dimension of the source array shall have the same number of elements as the target array." (5.7). `real a[0:1][0:2]` takes `real b[1:2][2:0]` and refuses `real c[0:2][0:1]` and `real d[0:5]` (`an array with the ranges [0:1][0:2] is assigned an array with the ranges [0:2][0:1]`).
- What it costs: an index that is a constant leaves a part of the array, and only the other indices select in it. `m[3][j]` of an array with 64 rows of 64 searches among 64 elements, and the limit of 2048 counts those; `m[i][j]` searches among all of them. Two run-time indices are put together to one place first (some integer operations without a branch); from there on the array is one with a single range: a grid of 32 by 32 that loops fill and read compiles in 3 s and one of 64 by 32 in 10 s with `-s`, their twins with one range and the place computed by hand in 4 s and 15 s.

Not supported yet: a part of an array with more than one range (a row, a slice) as a value, an argument or a destination. An array as an argument of an analog function: see [Analog functions](#analog-functions).

Tests: `arrays_declaration`, `arrays_runtime_index`, `arrays_evaluation_order`, `arrays_scopes`, `arrays_whole_assignment`, `arrays_replication`, `arrays_large` and `arrays_multidim` (each holds its module against a twin or against its formula, with `-s` and without), `array_runtime_index_is_linear` (what the compiler builds for a run-time index grows with the number of elements, not with its square), the errors in `test_data/ui/array_var_errors.va`, `test_data/ui/array_assign_errors.va`, `test_data/ui/array_replication_errors.va`, `test_data/ui/array_limit_errors.va` and `test_data/ui/array_multidim_errors.va` (59 errors of arrays with more than one range). Checked in ngspice with four models and their twins (a sampled moving average with a delay line in an array, a 4 bit converter, a table with interpolation, a weighted delay line that one assignment shifts) at three time scales and two tolerances, with `-s` and without: the same time points and the same output as the twin, and the values of the definition.

Arrays of parameters
====================
"Verilog-AMS HDL includes behavioral extensions which utilize arrays. It requires these arrays be initialized in their definitions and allows overriding their values, as with other parameter types." (Verilog-AMS 2023, 3.4.4), with the example `parameter real poles[0:3] = '{ 1.0, 3.198, 4.554, 2.00 };`. The weights of a filter, the coefficients of a transfer function and the entries of a table are parameters of this kind.
```verilog
module lowpass(in, out);
    input in;
    output out;
    electrical in, out;
    parameter real num[0:1] = '{1.0, 0.0};
    parameter real den[0:2] = '{1.0, 2u, 1p} from [0:inf);
    analog V(out) <+ laplace_nd(V(in), num, den);
endmodule
```
In ngspice the values of an array parameter of the model stand in brackets on the model card:
```
.model lp lowpass num=[2 100n] den=[0.5 3u 4p]
```
An array parameter is taken apart when the module is compiled, like an array variable: in the module every element is a parameter of its own. The simulator sees the array: the descriptor of the compiled module has one parameter with the name of the array and the number of its elements (`len` of `OsdiParamOpvar`), the simulator sets all values at once, and `access` gives it the address of the first, behind which the others follow in the order of the range.

The language:
- `parameter real c[0:3] = '{1.0, 2.0, 3.0, 4.0};` is "parameter_identifier range = constant_assignment_pattern { value_range }" (Syntax 3-2). The type is `real`, `integer` or `string` and has to be written: "A type of a parameter array shall be given in the declaration." (3.4.4; `an array parameter is declared without a type`). `localparam` declares an array in the same way.
- The range is `[left:right]`, ascending or descending, with negative bounds if wanted. The default is an assignment pattern with one value per element, in the order of the range from its left bound to its right one: `parameter integer w[2:0] = '{4, 2, 1};` gives `w[2]` the value 4. A value of the other numeric type is converted as for a single parameter. A list of values can stand several times: `parameter real data2[0:4] = '{ 5{0.0} };` (see [Arrays of variables](#arrays-of-variables)).
- A range of values holds for every element: with `from [0:inf)` no element may be negative, with `exclude 3` none may be 3. The simulator is told the array, not the element, that is out of bounds.
- `c[i]` is read like an element of an array variable: with an index that is known when the module is compiled it is the parameter of that element, with any other integer index the element is selected when the module runs, and an index outside of the range then reads 0 (the empty string). An index that is constant and outside of the range is an error, and so is a real index.
- An element stands wherever a parameter does: in the default of another parameter (`parameter real twice = 2*c[1];`), in an analog function of the module, in the statement of an event. Nothing is assigned to it (`invalid destination for assignment`).
- The name of the array without an index stands for the whole array in three places: as the coefficients or the roots of a Laplace transform filter (`laplace_nd(V(in), num, den)`, the values from the left bound to the right one), in `$param_given(c)`, and in `aliasparam coef = c;`, which gives the array a second name for the simulator. Anywhere else it is an error (`'c' requires a bit-select [i]`).
- An array is given as a whole or not at all: `$param_given(c)` is true when the simulator has set the array. The simulator sets as many values as the array has elements: "An array assigned to an instance of a module to override the default value of an array parameter shall be of the exact size of the parameter array, as determined by its declaration." (3.4.4)
- An array parameter can be one of the instance (`(* type = "instance" *)`) like any other parameter. It can be a `localparam` and can be declared in a named block; it is a local parameter then, which the simulator does not see (see [Local parameters](#local-parameters)).
- The bounds are known when the module is compiled, as those of an array variable: integer literals, integer operators and macros. The standard goes further ("Since array range in the parameter array declaration may depend on previously-declared parameters, the array size may be changed by overriding the appropriate parameters."); here a parameter as a bound is an error (`the range of an array parameter is not a constant expression`), because the number of values of a parameter is part of the compiled module.
- An array parameter has at most 4096 elements (`an array parameter with 5000 elements is not supported: the limit is 4096`). Every element is a parameter of the compiled module, and the time to compile a module grows with the square of the number of its parameters, of an array or not: 1000, 2000 and 4096 parameters take 3 s, 10 s and 58 s (LLVM 21, the machine of the tests).

- An array parameter can have more than one range (3.4.8), as an array variable can: `parameter real c[0:2][0:2] = '{'{0.0, 0.2, 0.2}, '{0.2, 0.0, 0.2}, '{0.2, 0.2, 0.0}};`. To the simulator it is one parameter with a value for each element, in the order of the pattern (the last index runs first): nine values here.

Not supported yet: a range that depends on a parameter.

In the simulators:
- The ngspice fork (branch `ver_55`, measured with its commit `af4c17f6f`) reads an array parameter as `name=[v1 v2 ...]`, with blanks or commas between the values: one of the model on a model card, one of the instance on the line of the instance (`n1 a 0 m1 k=[0.5 4]`) and on a model card (`913cc9b83`; before that commit the brackets were read for an array of the model only). The older spellings for an array of the instance are still read: a bare list on the line of the instance (`k=0.5 4`) and a text in quotes on a model card (`k="2 3"`).
  - A wrong number of values on a card is refused (`array parameter c takes 4 values, 3 given`), and so are one value without brackets for an array of the model (`array parameter c takes 4 values in brackets, c=[v1 v2 ...]: 1 given without brackets`) and an element outside of the range of values (`Parameter c is out of bounds!`).
  - A real value for an element of an integer array is converted as for a single integer parameter, by the rule of the standard: "If the fractional part of the real number is exactly 0.5, it shall be rounded away from zero." (4.2.1.1): `e=[6.4 -2.5 3.5]` is 6, -3 and 4 (`5c4277fc6`; before that commit -2.5 became -2). The range of values is checked after the conversion: with `exclude 7` the value 6.5 is refused.
  - The values can be read back as a vector, `@model[c]` and `@instance[k]`, by an alias as well, in the order of the card (`db50b748c`; before that commit the question ended ngspice). Before the first analysis an array that the card does not give reads 0, after it its default values: the defaults are set when ngspice sets the model up.
  - An array of strings can be declared and is read with its default values; ngspice has no spelling to set one.
  - An array with more than one range is given as one list in one pair of brackets, in the order of its pattern: `c=[0 0.1 0.2 0.3 0 0.4 0.5 0.6 0]` for `parameter real c[0:2][0:2]` is `'{'{0, 0.1, 0.2}, '{0.3, 0, 0.4}, '{0.5, 0.6, 0}}`. The number of values is checked against the number of all elements; brackets inside the brackets are not read (measured with its commit `7af5090c8`).
- VACASK (0.3.4) loads a module with array parameters and uses their default values. It does not set one: `OSDI parameter id=2 has unsupported type (real vector).`

Tests: `arrays_parameters` (the descriptor, the values that the model holds, the given flags, every index from below the range to above it, the range of values for every element) and `arrays_parameter_scopes` (an analog function, a named block, an alias), `laplace_nd_array_params` and `laplace_zp_array_params`, each with `-s` and without; the errors in `test_data/ui/array_param_errors.va` and `test_data/ui/array_limit_errors.va`. Checked in ngspice with four models and their twins with single parameters (a polynomial conductance, a second-order filter, a sampled FIR filter with its weights in an array parameter, a selection among strings), with `-s` and without: the same numbers as the twin and the values of the definition, for the default values and for values set on the model card and on the instance, for real values given to an integer array, and for the values read back.

Vector branches
===============
"If one of the terminals of a branch is a vector net, then the other terminal shall either be a scalar net or a vector net of the same size. In the latter case, the branch is referred to as a vector branch." (Verilog-AMS 2023, 3.12) A branch with a bus as a terminal is one branch for each net of the bus, and an access function takes one of them: `I(br[2])`.
```verilog
`include "disciplines.vams"
module bank(a, b, c);
    inout [0:3] a, b;
    inout c;
    electrical [0:3] a, b;
    electrical c;
    parameter real g = 1m;
    genvar i;
    branch (a, b) br;   // br[i] joins a[i] and b[i]
    branch (a, c) bs;   // bs[i] joins a[i] and c
    branch (b) bg;      // bg[i] joins b[i] and the ground
    analog begin
        for (i = 0; i < 4; i = i + 1) begin
            I(br[i]) <+ g*(i + 1)*V(br[i]);
            I(bs[i]) <+ ddt(1p*V(bs[i]));
            V(bg[i]) <+ 1k*I(bg[i]);
        end
    end
endmodule
```
A vector branch is declared element by element when the module is compiled, as a bus is declared bit by bit: `br[0]` to `br[3]` are four branches between two nets each, and the module is the one with these branches written out by hand under the names of the elements (`branch (a[0], b[0]) \br[0] ;`): the two compile to the same library. Behind the declarations the compiler has the elements, and of the vector its name and its range, for the index. So an element is everything that a branch between two nets is: the destination of a flow or of a potential contribution (also of both, each under an `if`: a switch), a probe, the destination of an indirect assignment, the flow that a `ddx` derives by, a branch with noise. A vector branch adds no unknown to the module. The flow of an element with a potential contribution is one, as that of any branch, and is named after the element: `flow(bg[1])`.

The language:
- The terminals are nets, and one of them at least is a vector: a bus without an index, or a part of a bus (`a[1:2]`, see *A part of a bus as a terminal* below).
- Two buses have the same size (the sentence above). Two buses of different sizes are one error at the declaration, with both terminals and both sizes (`the terminals 'a' and 'b' of a branch are vectors of different sizes: 4 and 3`), once for a declaration with several names. A use of an element is no further error.
- A bus and a scalar net: "When one terminal is a vector and the other is a scalar, a singular scalar branch connects to each scalar net in the vector terminal and each terminal of the vector branch connects to the scalar terminal, as shown in Figure 3-2." (3.12) Every element ends at the scalar net, on the side where it is written (`branch (c, a) bt;`). A bit of a bus is a scalar net (`branch (a[3], b) bm;`), and so are a net of an instance and a bit of a bus of an instance (`branch (x1.n, a) bh;`, `branch (a, x1.w[1]) bw;`).
- A bus alone: "Only one net need be specified, in which case the second net defaults to ground and the discipline for the branch is derived from the specified net." (3.12) Every element goes from its net to the ground.
- A bus of one net is a bus: `electrical [5:5] p; branch (p, c) s;` has the one element `s[0]`, `I(s)` is the error of a name without an index, and `branch (p, a) m;` with the four nets of `a` is the error of two sizes (1 and 4).
- Without a range on the name of the branch the elements are indexed from 0, whatever the ranges of the buses are: "If the range of the vector branch is not specified then the indexing of the vector branch shall start at 0." (3.12) The example of the standard, `electrical [3:5]a; electrical [1:3]b; branch (a,b) br1;`, has `br1[0]` to `br1[2]` ("Branch br1 is of size 3 and can be indexed from 0 to 2"). With a range they have the indices of that range (see *A range on the name of the branch* below).
- Which nets an element joins: "When both terminals are vectors, the scalar branches that make up the vector branch connect to the corresponding scalar nets of the vector terminals, as shown in Figure 3-1." (3.12) Here the nets correspond by position, from left to right of each range as it is declared: `br1[0]` joins `a[3]` and `b[1]`, the leftmost nets, and `br1[2]` joins `a[5]` and `b[3]` (see the first of the open points below).
- An access function takes one element, `V(br[2])`, `I(br[i])`: "Verilog-AMS HDL allows ports, nets, and branches to be arranged as vectors, however, the access functions can only be applied to scalars or individual elements of a vector." (5.5.2) The name without an index is an error: `V(br)` is `'br' requires a bit-select [i]`.
- "The index must be a constant expression, though it may include genvar variables." (5.5.2) The index is what the index of a bit of a bus is: integer literals, integer operators and genvars, and a macro can set it. A variable, a parameter and a real are errors (`vector branch index must be a constant`), and so is an index outside the range (`vector branch index out of range`, with the range of the branch: `this vector branch has the range [0:3]`). Inside an `if` on a genvar that rules the index out there is none, as for a bus. A second index, `br[0][1]`, is `'br' has 1 range and is used with 2 indices`.
- The name of a vector branch is one name of its module. Anything else that is declared with it is declared twice (`'br' was already declared in this scope`), once for the name and not once for each element: a variable, a net, a genvar, another branch, and also what is declared piece by piece as the vector branch is (a bus, an array variable, an array parameter, an array of instances), whichever comes first and however many declarations the name has. A vector branch with the name of the bus that is its terminal (`branch (a, b) a;`) is that one error, also where the module reads a bit of the bus (`V(a[0])`); a contribution to a bit of that bus (`I(a[0], b[0]) <+ ...`) has an error of its own after it (`invalid destination for branch contribution`).
- An element can be named by a path from its module, as a net and a branch between two nets can: `V(bank.br[1])`. What is wrong with such a path is said as for a bit of a bus by a path: `V(bank.br)` is `'br' was not found in 'bank'`, `V(bank.br[4])` is `'br[4]' was not found in 'bank'`, and a variable as the index is `bus bit-select index must be a constant`. Where the branch has a range on its name, an index outside of that range is `vector branch index out of range` by a path as well. For an element of a vector branch of an instance (`V(x1.br[1])`) see *An element of an instance by a path* below.
- "The disciplines for the specified nets shall be compatible (see 3.11)." (3.12) What is wrong with a terminal is said once for the vector branch, with the name of the bus (`nodes 'a' and 't' of branch 'bt' have incompatible disciplines!`).
- A port of an instance is connected to a net, and a vector branch is none: `leaf x1(br, c);` is `'br' is a vector branch of module 'bank', not a net`, at the connection.

What the standard leaves open, and what is done here:
- **Which nets correspond when the two ranges run in opposite directions.** The standard has the one sentence on the corresponding nets (above); its one example has two ranges that run the same way (`[3:5]` and `[1:3]`), and says the size of the branch and its indices, not the nets of an element. The choice here is the position, from left to right of each range as it is declared: with `electrical [0:2] p; electrical [2:0] q; branch (p, q) bd;` the element `bd[0]` joins `p[0]` and `q[2]`, and `bd[2]` joins `p[2]` and `q[0]`. A bus at a bus port of an instance is connected the same way: its leftmost net at the leftmost bit of the port.
- **A bus alone.** The standard has the sentence on one net and the sentence on a vector and a scalar, and none on a vector that is the only terminal. Here the ground is the scalar net of that branch: one element for each net of the bus.
- **Which branches are vector branches.** The standard calls the branch between two vector nets a vector branch, and has "each terminal of the vector branch" for the one between a vector and a scalar. Here both are, and the bus alone: indexed from 0 where no range is on the name, and used by their elements.
- **An index outside the range.** The standard has no sentence on it. Here it is an error when the module is compiled (above).
- **A range on the name of the branch, and a part of a bus as a terminal.** The syntax has both ("branch_identifier [ range ]", "net_identifier [ constant_range_expression ]", Syntax 3-9). The text says how a branch is indexed "If the range of the vector branch is not specified", and nothing of a range that is, nor of the nets of a part of a bus. Here the leftmost index of the range names the leftmost pair of nets, and a part of a bus is its nets in the order that it is written, as it is at the port of an instance (both below).
- **The elements of the branch of a bus port.** The standard has "A port branch is a vector branch if the port identifier is a vector port." (3.12.1), and its example there is the branch of a scalar port. Here the elements are indexed as those of a vector branch between nets are: from 0 at the leftmost bit of the port as it is declared, or by the range on the name (see *The branch of a bus port* below).

One point is not open, and is not as the standard has it: "The operands of a constant expression consists of constant numbers and parameter names" (4.1), so the index of an element may be a parameter there. Here a parameter is refused, as it is in the index of a bit of a bus: the branches of a module are fixed when it is compiled (see [Analog for-loops with a genvar](#analog-for-loops-with-a-genvar)).

**A part of a bus as a terminal.** `a[1:2]` as a terminal ("net_identifier [ constant_range_expression ]", Syntax 3-9) is a vector of the nets `a[1]` and `a[2]`. A part is its nets in the order that it is written, from its left bound to its right one, whichever way the range of the bus runs, as it is at the port of an instance. The elements pair by position from the left of each terminal, as for two buses:
```verilog
// electrical [0:3] a, b;  electrical c;
branch (a[1:2], b[3:2]) bp;   // bp[0] joins a[1] and b[3], bp[1] joins a[2] and b[2]
branch (c, a[2:1]) bq;        // bq[0] joins c and a[2], bq[1] joins c and a[1]
branch (a[2:1]) bg;           // bg[0] joins a[2] and the ground, bg[1] joins a[1] and the ground
```
Each is the module with these elements written out by hand: the same library.
- The other terminal is what it is beside a bus: a part or a bus of the same size, a scalar net, or none. Two sizes are the error of two buses, with the terminals as they are written: `branch (a[0:2], b[0:1]) bz;` is `the terminals 'a[0:2]' and 'b[0:1]' of a branch are vectors of different sizes: 3 and 2`.
- A part of one net is a vector of one element, as a bus of one net is: `branch (a[2:2], c) b1;` has the element `b1[0]`, and `V(b1)` is `'b1' requires a bit-select [i]`.
- Both bounds name a bit of the bus: `branch (a[3:4], c) bo;` is `bus slice 'a[3:4]' is outside the declared range of 'a'`.
- A part is one of a bus of the module: `branch (c[0:1], a[0:1]) bn;` with the net `c` is `bus slice 'c[0:1]' does not name a bus`, and so is a part of a bus of an instance (`x1.w[0:1]`).
- The bounds are constants of the declaration (see *A constant of a declaration and of a port connection* below).

**A range on the name of the branch.** `branch (a, b) br[5:2];` ("branch_identifier [ range ]", Syntax 3-9) gives the elements the indices of the range, and the leftmost index names the leftmost pair of nets: with `electrical [0:3] a, b;` the element `br[5]` joins `a[0]` and `b[0]`, `br[4]` joins `a[1]` and `b[1]`, and `br[2]` joins `a[3]` and `b[3]`. It is the module with these elements written out by hand (`branch (a[0], b[0]) \br[5] ;`): the same library. The range rises or falls, and a bound may be below zero (`br[-1:2]`). A branch from a bus to a scalar net, one from a bus to the ground and one with a part of a bus take a range as well: `branch (a[3:1], b[0:2]) br[7:5];` has `br[7]` between `a[3]` and `b[0]`, and `br[5]` between `a[1]` and `b[2]`.
- Each name of a declaration has its own range or none: `branch (a, b) p[1:4], q;` has the elements `p[1]` to `p[4]` and `q[0]` to `q[3]`.
- The range has one index for each element: `branch (a, b) br[0:2];` is `the range [0:2] of the vector branch 'br' has 3 indices for 4 elements`.
- Only a vector branch has a range: `branch (a[0], c) s[0:0];` is `the branch 's' has the range [0:0] and no vector terminal`.
- The bounds are constants of the declaration (below): `branch (a, b) br[5:k];` with a parameter `k` is `the range of a vector branch is not a constant expression`.
- An index outside of the range is the error of an index outside (above), with the range of the declaration: after `branch (a, b) br[1:4];`, `V(br[0])` is `vector branch index out of range` with `this vector branch has the range [1:4]`.

**The branch of a bus port.** "A port branch is a vector branch if the port identifier is a vector port." (3.12.1) `branch (<o>) po;` with a bus port `o` declares one port branch for each bit of the port (for a port branch see [The flow into a port](#the-flow-into-a-port)). The elements are indexed as those of a vector branch between nets are: `po[0]` is the leftmost bit of the port as it is declared, and with a range on the name the leftmost index names that bit. `I(po[k])` is what `I(<o[i]>)` is for that bit:
```verilog
// inout [3:1] o;
branch (<o>) po;        // I(po[0]) is I(<o[3]>), I(po[2]) is I(<o[1]>)
branch (<o>) pr[5:7];   // I(pr[5]) is I(<o[3]>), I(pr[7]) is I(<o[1]>)
```
A module that reads `I(po[0])` is the module that reads `I(<o[3]>)`: the same library, with the unknown `flow(<o[3]>)`. The declaration alone adds no unknown.
- An element is a port branch, and not a branch between two nets: its flow is read, and it is refused where the flow into a port is, in the same words (`I(po[1]) <+ ...` is `the flow into a port is the destination of a contribution`, `V(po[1])` is `access of port-branch potential`).
- The index is that of an element of a vector branch: `I(po)` is `'po' requires a bit-select [i]`, an index outside is `vector branch index out of range`, and a variable is `vector branch index must be a constant`.
- A range on the name has one index for each bit of the port (`branch (<o>) pq[0:1];` is `the range [0:1] of the vector branch 'pq' has 2 indices for 3 elements`), and the branch of a scalar port has none (`branch (<c>) pc[0:0];` is `the branch 'pc' has the range [0:0] and no vector terminal`).
- A port branch is declared for a port: `branch (<o[1]>) pt;` is `a port branch is declared for a port, and 'o[1]' is a bit of one`, a part of a port (`branch (<o[2:1]>) px;`) is `unexpected token ':'; expected ']'`, and a bus that is no port (`branch (<w>) pw;`) is `expected a port reference but no direction was declared for net 'w'`.

**In an instance.** A module with a vector branch can be the module of an instance, with every form above: between two buses, from a bus to a scalar net, from a bus to the ground, with a part of a bus as a terminal, with a range on the name, and the branch of a bus port. The instance is what the declarations and the statements of its module are in the module that has it (see [The names of an instance](#the-names-of-an-instance)), on the nets that its ports are connected to: element k joins the k-th nets from the left of the terminals as the module of the instance declares them, and the leftmost bit of a bus port is at the leftmost net of its connection. The standard has its sentences on the nets of an element for the terminals of a declaration (above), and none for a terminal that is a port of an instance. With `bank` of the first example:
```verilog
module top(p, q, c, d);
    inout [0:3] p, q;
    inout c, d;
    electrical [0:3] p, q;
    electrical c, d;
    bank x1(p, q[3:0], c);        // x1.br[0] joins p[0] and q[3], x1.bg[0] joins q[3] and the ground
    bank x2({d, p[2:0]}, q, c);   // x2.br[0] joins d and q[0], x2.br[3] joins p[0] and q[3]
endmodule
```
A terminal that is a bus port is written in one of two ways:
- **In place.** Where the nets of the port, from its leftmost bit to its rightmost one, are bits of one bus of the module that has the instance, in the order of that bus or against it, the terminal is that part of the bus: `x1` is `branch (p[0:3], q[3:0]) x1__br;`, `branch (p[0:3], c) x1__bs;` and `branch (q[3:0]) x1__bg;`. It is so for a bus, for a part of a bus and for a concatenation of such bits (`{s[4], s[3], s[2]}` is the part `s[4:2]`), and a port of one bit at a bit of a bus is the part of that bit (`p[1:1]`). Nothing is added for the port: the module is the one with the vector branches declared on those parts by hand, and has the same library.
- **Tied.** With any other connection the port is a bus of the instance, each bit of it is tied to its net by a potential of zero, and the terminal is that bus: `x2` is `branch (x2__a, q[0:3]) x2__br;`, `branch (x2__a, c) x2__bs;` and `branch (q[0:3]) x2__bg;`, with `electrical [0:3] x2__a;` and the ties `analog V(x2__a[0], d) <+ 0;`, `analog V(x2__a[1], p[2]) <+ 0;`, `analog V(x2__a[2], p[1]) <+ 0;` and `analog V(x2__a[3], p[0]) <+ 0;`, and the module with this text in the place of the instance has the same library. It is so for a concatenation with a net that is no bit of a bus, with bits of two buses, with bits of one bus that are not next to each other (`{p[0], p[2]}`) or in another order (`{p[0], p[2], p[1]}`), for one net at several bits (`{d, d, d}`, `{p[1], p[1]}`), and for a net that is no bit of a bus at a port of one bit. A bit and its net are one node, by the node collapsing of OSDI: the descriptor has the nodes `x2__a[0]` to `x2__a[3]`, each in a pair with its net, the pairs are collapsed, and with the pairs merged the unknowns, the residuals and the matrix are those of the module with the elements on the nets themselves (the flow of an element across a tie among them: *The flow of an element across a tie* below). The tie is written with the access function of the potential of the port's discipline (`analog Temp(x1__t[0], t1) <+ 0;` for a `thermal` port).

What else holds for the instance:
- A terminal that is a part of the bus port (`branch (a[1:2], c) bp;`) goes by the nets of that part: it is in place where they are a part of one bus, whatever the other bits of the port are connected to (a port of three bits at `{d, p[0], p[1]}` gives `branch (p[0:1], c) x1__bp;`), and otherwise the port is a bus of the instance and the terminal is that part of it (`branch (x1__a[1:2], c) x1__bp;`).
- A port that the instance leaves open is the bus of the instance without a tie: `bank x3(.b(q), .c(c));` has the bus `x3__a`, and its nets `x3__a[0]` to `x3__a[3]` are nodes that nothing else is connected to (they are not the nets `x1__open__a_0_` of an open bus port that is no terminal of a vector branch).
- A terminal that is a scalar port is the net of that port (the net `x1__open__c` where it is left open), and a bus that the module of the instance declares itself is a bus of the instance (`x1__w`): nothing is tied for either.
- A range on the name is kept as it is written: `x1__br[5:3]`.
- Every instance has elements of its own: `x_0__br` and `x_1__br` for the array of instances `x[0:1]`, and `y1__x__br` for an instance `x` in an instance `y1`, on the nets that the port of the instance around it is connected to. A port that is tied there is the bus of the innermost instance (`y1__x__a`), also where the module in between has its own port left open: the bus is tied to the nets of that open port (`y1__open__f_0_`).
- A module with a vector branch can have instances itself.
- A bit of a bus port that the module selects with a genvar or a constant expression (`a[i]` in a loop) is a bit of the bus of the instance where the port is one, tied or left open, and the rule for such a port (see [Instantiations](#instantiations-port-connections-and-the-messages-of-a-file-that-has-one): `connect the port to a bus or to a net`) does not refuse the connection. Where every terminal at the port is in place, the port is its nets and the rule holds as without a vector branch: a module with `branch (a[1:2], c) bp;` and `a[i]` in a loop is refused at `{d, p[0], p[1]}` and compiles at `{d, p[0], d}`.

**The names in an instance.** The vector branch `br` of the instance `x1` is `x1__br`, its elements are `x1__br[0]` to `x1__br[3]`, and the flow of an element that is an unknown has the name of the element: `flow(x1__bg[1])` for the potential contribution of `bank`, and `flow(x1__br[1])` where the flow of an element with a flow contribution is read, in the module of the instance (`I(br[1])`) or by a path (`I(x1.br[1])`). An item of the module that has the instance with the name of the branch is refused as two items with one name are (see [The names of an instance](#the-names-of-an-instance)): `real x1__br;` beside `leaf x1(p, q, c);` is `vector branch 'br' of instance 'x1' (module 'leaf') and variable 'x1__br' of module 'top' both have the name 'x1__br' where the instances are flattened: rename the instance or that item of the module`. The bus of a port that is tied or left open is such an item: `electrical x1__a;` in the module that has the instance is `bus 'a' of instance 'x1' (module 'leaf') and net 'x1__a' of module 'top' both have the name 'x1__a' where the instances are flattened: rename the instance or that item of the module`. With the port in place there is no such bus, and a net `x1__a` of the module is a net of its own. Not done: an escaped name of the module that reads as an element or as a bit of that bus (`` electrical \x1__br[0] ; ``, `` electrical \x1__a[0] ; ``) is not found by that check, and the errors are those of the flattened text (`'x1__br[0]' was already declared in this scope`, `multiple discipline declarations for net 'x1__a[0]'`, at a line of `FILE__elaborated.va`).

**The branch of a bus port in an instance.** `I(po[k])` in the module of an instance is what `I(<o[i]>)` is there for the bit of that element (see *A bit of a bus port* in [The flow into a port](#the-flow-into-a-port)): the port is a bus of the instance, the bit of an element that is read is behind a branch with a potential of zero, and the other bits are tied to their nets. With `inout [3:1] o;` and a module that reads `I(po[0])`, the instance `x1` has the nodes `x1__o[1]` to `x1__o[3]` and the unknown `flow(x1__flow__o__3)`. Where an element is read with an index that is no integer literal, every bit is behind a branch. The declaration alone adds nothing: the port of a module that declares `branch (<o>) po;` and reads no element is the nets that it is connected to. No flow enters at a port that is left open: `I(po[k])` is 0 there. A module that declares the branch of a bus port which it declares ground, or whose discipline has no potential, is refused as the module of an instance in the words of the flow into such a port, also where it reads no element.

**An element of an instance by a path.** The standard has the path to an element ("hierarchical_branch_identifier [ constant_expression ]", Syntax 5-3), and "Potential and flow contributions to named and unnamed branches can be done hierarchically." (6.7.1) The module that has the instance reads an element and contributes to it by the name of the instance, a period and the element: `V(x1.br[1])`, `I(x1.br[0])`, `I(x1.br[2]) <+ 1u*V(c, d);`, `V(x1.bg[0]) <+ 2k*I(x1.bg[0]);`. The path is the element of the flattened module (`x1__br[1]`), as the path to a branch between two nets of an instance is (see [Paths into instances](#paths-into-instances-and-through-named-blocks)): also into an element of an array of instances (`x[0].br[1]`), through an instance in an instance (`y1.x.br[0]`), with the name of the module in front (`top.x1.br[0]`), and in front of the instantiation. A flow that a path reads is an unknown of the module with the name of the element: `flow(x1__br[0])`.
- The index is that of a bit of a bus which an instance declares: it is made of integer literals and integer operators (`x1.br[1+1]`), or it is a genvar in a loop of the module that has the path (`x1.br[k]`). A parameter, a local parameter, a variable and a real are `bus bit-select index must be a constant`, and a genvar outside of a loop on it is `genvar 'g' is read outside a loop on it`.
- An index that the branch has no element for is `'br[4]' was not found in 'x1'`, also where the branch has a range on its name (`x1.bn[0]` with `bn[5:3]`: `'bn[0]' was not found in 'x1'`), and the name without an index is `'br' was not found in 'x1'`. A contribution to an element that is not there has a second error behind that one (`invalid destination for branch contribution`).

**An element of the branch of a bus port by a path.** "Potential and flow access for named and unnamed branches (including port branches) can be done hierarchically." (6.7.1) `I(x1.po[1])` is the flow into the bit of that element of the port of the instance `x1`. The path counts as a read of the element: its bit is behind a branch as it is where the module of the instance reads `I(po[1])` itself, whether that module reads the element or not, and the path is the flow of that branch. With `inout [3:1] o;` and a module that reads no element, `I(x1.po[1])` gives the instance the unknown `flow(x1__flow__o__2)`, and the bit `x1__o[2]` is a node of its own. Nothing else gets a branch: not a bit that neither the module nor a path reads, and not the port of another instance of the module. It is so at a bus, at a part of one and at a concatenation, for an element of an array of instances (`x[1].po[2]`) and through an instance in an instance (`y1.x.po[0]`).
- The index is an integer literal, as that of a bit of a bus port by a path is (`x2.w[0]`): `I(x1.po[1+1])` and a genvar are `path 'x1.po': 'po' is the branch of a bus port of an instance, and a path leads to one element of it that an integer selects ('x1.po[0]')`. A parameter and a variable are `bus bit-select index must be a constant`, an element that is not there is `'po[3]' was not found in 'x1'`, and the name without an index is `'po' was not found in 'x1'`.
- The flow is read: `V(x1.po[1])` is `access of port-branch potential`, and `I(x1.po[1]) <+ ...` is `the flow into a port is the destination of a contribution`.
- At a port that the instance leaves open the path is refused in the words of the branch of a port that is one net: `path 'x1.po': 'po' is a branch of the port 'o' of an instance, and that port is left open: no flow enters there, and a path to such a branch is not supported`.
- A path in the value that an instantiation assigns to a parameter (`res #(.g(I(x1.po[1]))) r1(c, d);`) is no read of the element. Where the module of the instance does not read it either, the path is `path 'x1.po[1]': 'po[1]' is an element of the branch of the port 'o' of an instance, and no branch leads into that bit of the port: a path to such an element is not supported`; where it does, the flow is no constant (`nature access is not allowed in constants`, at a line of `FILE__elaborated.va`). The same message is a second error behind that of a module which declares the branch of a port whose discipline has no potential (above).
- The messages that begin with `path` name the path and have no place in the file.

**A bus port without a potential.** A tie is a potential of zero, so a bus port whose discipline has no potential cannot be tied. A module with a vector branch at such a port (`current [0:1] a; branch (a) bg;`) is the module of an instance where the port is in place (`leaf x1(p[1:0], c);`) and where it is left open (its nets are `x1__a[0]` and `x1__a[1]`). With a connection that needs the tie it is refused at the instantiation: `leaf x1({d, e}, c);` is `module 'leaf' has the vector branch 'bg' at its bus port 'a', whose discipline has no potential, and the instance 'x1' of module 'top' connects that port to nets that are not a part of one bus: such a port cannot be tied to its nets`. For an array of instances it is said once, with the first of them (`'x[0]'`). A module that has an instance of the module with that instantiation is told the same for the instance inside (`'y1.x1'`), at its own instantiation.

**The flow of an element across a tie.** An element with a potential contribution whose two ends are the two nets of one tie is a source of potential beside a potential of zero (see [The flow of a potential of zero](#the-flow-of-a-potential-of-zero)): its flow is an unknown, with the equation of the element and no potential across it.
```verilog
module leaf(a, b, c);
    inout [0:1] a, b;
    inout c;
    electrical [0:1] a, b;
    electrical c;
    branch (a, b) br;
    analog begin
        V(br[0]) <+ 2k*I(br[0]) + 2m;
        I(br[1]) <+ 1m*V(br[1]);
        I(c) <+ 3*I(br[0]);
    end
endmodule
module top(q, c, d);
    inout [0:1] q;
    inout c, d;
    electrical [0:1] q;
    electrical c, d;
    leaf x1({q[0], d}, q, c);
endmodule
```
The port `a` is tied (`x1__a[0]` to `q[0]`, `x1__a[1]` to `d`) and the port `b` is in place, so `br[0]` joins `x1__a[0]` and `q[0]`, which are one node. Its flow is the unknown `flow(x1__br[0])` of the equation `2k*I + 2m = 0`, which is -1 uA, and `I(c) <+ 3*I(br[0])` is -3 uA, as with the element written on the nets themselves (a branch from `q[0]` to `q[0]`). The file compiles without a message.
- The same holds for what reads that flow by a path from the module that has the instance (`I(x1.br[0])`), and for an element from a bus port to a scalar port (`branch (a, c) bs;`) whose bit is tied to the net that the scalar port is connected to (the port `a` at `{c, d}`, the port `c` at `c`).
- Before, that flow was no unknown in `top` (the pair of `flow(x1__br[0])` and the ground was among those that are collapsed), `I(br[0])` read 0, and nothing flowed at `c`. That was no limit of the instance: the tie written by hand read the same, and so did every source of potential beside the potential of zero of another branch.
- The rows of `q[0]`, `q[1]` and `d` are those of the circuit on the nets, as they were.
- As before, the flow is an unknown for an element with a flow contribution across the tie (`I(br[0]) <+ 1m*V(br[0]) + 5u;`: 5 uA), for an element with a potential contribution from a tied bit to another net (`leaf x1({d, q[0]}, q, c);`), in the instance with both ports tied to the same nets (`leaf x1({q[0], d}, {q[0], d}, c);`), and in the instance with its ports in place (`leaf x1(q, q, c);`).
- The module with the tie written by hand (`branch (x1__a, q[0:1]) x1__br;`, `electrical [0:1] x1__a;`, `analog V(x1__a[0], q[0]) <+ 0;`, `analog V(x1__a[1], d) <+ 0;`) has the same library as `top`.

**A constant of a declaration and of a port connection.** The index of a bit of a bus and the bounds of a part of a bus, as a terminal of a branch and at the port of an instance, the range on the name of a branch, and the replication constant of a concatenation at a port have their value when the module is compiled. Such a constant is a genvar expression without a genvar (see [Analog for-loops with a genvar](#analog-for-loops-with-a-genvar)): integer literals, parentheses and the operators `+ - * / %` (`+` and `-` with one operand as well), `<< >>`, `& | ^ ~^ ^~ ~`, `< <= > >= == !=`, `! && ||` and `?:`, and a macro can stand in it. `branch (a[1+1], b[0]) s;` is the scalar branch between `a[2]` and `b[0]`, `branch (a[1<<1:2>>1], c) br;` is `branch (a[2:1], c) br;`, and `bus2 x1(a[1<<1:2>>1], c);` is `bus2 x1(a[2:1], c);`: each compiles to the library of the other.

What has no value when the module is compiled is no such constant: a parameter, a local parameter, a variable, a genvar (a declaration and a port connection stand in no loop), a call of a function, a real, a string, `**`, a division by zero, a shift by less than 0 or by more than 31 bits, and a value that does not fit in 32 bits. What is said of it depends on the place:
- the index of a bit as a terminal of a branch (`branch (a[k], c) s;` with a parameter `k`): `bit-select index is not a constant expression`. An index that is a constant and outside of the bus (`a[1+3]` of `electrical [0:3] a;`) is `bit-select index 4 is out of range for bus 'a[0:3]'`;
- a bound of a part of a bus, as a terminal of a branch and at a port (`a[0:k]`): `bus slice 'a[0:k]' requires constant integer bounds`;
- the range on the name of a branch (`br[5:k]`): `the range of a vector branch is not a constant expression`;
- the index of a bit at a port (`leaf x1(a[k], c);`): a parameter, a variable and a genvar are `the index of 'a[k]' is not made of integer literals and integer operators: the bit that a port is connected to is known when the module is compiled`; a real, a string and `**` are `bus bit-select index must be a constant`, and a division by zero is `division by zero in a constant expression: 1 / 0`;
- the replication constant (`{k{c}}`): a parameter, a variable and a genvar are `the replication constant of '{k{c}}' is not made of integer literals and integer operators: the nets that a port is connected to are known when the module is compiled`; a real, a string, `**` and a division by zero are `the replication constant of '{1.0{c}}' is not a constant integer of zero or more`.

The range of an array of instances is no such constant: it is made of integer literals (see [Instantiations](#instantiations-port-connections-and-the-messages-of-a-file-that-has-one)).

Not supported, each an error:
- an indexed part of a bus as a terminal (`a[0+:2]`, `a[3-:2]`) and an indexed range on the name of the branch (`br[0+:4]`): `` an indexed part select (`+:`, `-:`) is not supported here; write both bounds, `[left:right]` ``, also at the port of an instance (`bus2 x1(a[0+:2], c);`);
- a bus of an instance as a terminal (`branch (x1.w, b) br;`): `'w' was not found in 'x1'`.

A use of a branch whose declaration is refused is no error of its own, where the branch is read and where it is the destination of a contribution: the declaration is the one error. That is so for a part of a bus that is refused (outside of its bus, of no bus, with a bound that is no constant, an indexed part), for a range on the name that is refused (of another size than the branch, with a bound that is no constant, on a scalar branch, an indexed range), for two vector terminals of different sizes, and for a bit that is outside of its bus or that no constant selects; a read of a port branch whose declaration is refused is no error of its own either. A bus of an instance is the exception. With a bus of an instance alone (`branch (x1.w) br;`) a statement that uses an element has errors of its own (`invalid bus bit-select`, and for a contribution to the element `invalid destination for branch contribution` as well). A bus of an instance with a bus of the module (`branch (x1.w, b) br;`, `branch (b, x1.w) br;`) is a vector branch of the size of `b`: `V(br[0])` is no further error, `V(br[4])` is `vector branch index out of range`, and a contribution `I(br[0]) <+ ...` is `invalid destination for branch contribution`.

**The two declarations of a bus port.** "A port can be declared in both a port type declaration and a port direction declaration. If a port is declared as a vector, the range specification between the two declarations of a port shall be identical." (6.5.2) A bus port that is declared with two ranges is an error at each declaration with another range than its first one: `inout [0:3] a; electrical [3:0] a;` is `the declarations of 'a' have different ranges: [0:3] and [3:0]`, also with the direction in the module head (`module m(inout [0:3] a); electrical [3:0] a;`), and with the discipline first it is the error of the port direction declaration (`electrical [3:0] a; inout [0:3] a;`: `[3:0] and [0:3]`). The range is the same if its bounds have the same values (`[0:3]` and `[0:4-1]`), also where a macro or an include file brings it. The bits of a bus are counted from the left of its range, for the elements of a vector branch and for the ports of an instance, and a port with two ranges has two lefts. The error is new with vector branches, and it is that of every bus port, in a module with a vector branch or without one: a source that declares a bus port with two ranges is refused. That includes two ranges of the same size (`inout [0:3] a; electrical [1:4] a;`), a discipline that is declared in pieces (`inout [0:3] a; electrical [0:1] a; electrical [2:3] a;` is the error twice), and two ranges that leave a bit without a discipline: `input [0:3] d; electrical [0:1] d;` is the range error in front of the errors that it had (`no discipline for net 'd[2]'`).

What is not held against a range, because the sentence is about a port and its two kinds of declaration:
- A `ground` declaration, which may name some of the bits of a bus: `electrical [0:3] g; ground [0:1] g;` makes `g[0]` and `g[1]` the ground and leaves `g[2]` and `g[3]` nets, for a bus port and for a bus that is none, and in either order of the two declarations. `ground [3:0] g;` makes all four the ground.
- A bus without a port direction declaration: `electrical [0:1] w; electrical [2:3] w;` declares the four nets `w[0]` to `w[3]`. Two such declarations that share a bit are the error of that bit: `electrical [0:1] w; electrical [1:2] w;` is `multiple discipline declarations for net 'w[1]'`.

In these the range of the bus is that of the declaration that comes first, whatever that one declares. It is what an index is checked against and what a vector branch takes its elements from: after `ground [0:1] g; electrical [0:3] g;` the nets `g[2]` and `g[3]` are declared, `V(g[3])` is `bus bit-select index out of range`, and `branch (g) bg;` has the two elements `bg[0]` and `bg[1]`; after `electrical [0:1] w; electrical [2:3] w;` it is the same for `w`. After `ground [3:0] g; electrical [0:3] g;` the first element of `branch (g) bg;` is at `g[3]`. A `ground` declaration that names a bit beyond those of the discipline declares that bit: `electrical [0:3] g; ground [3:4] g;` is `no discipline for net 'g[4]'`.

In the simulators (`local-probes/ngspice-ver_55/vector-branch`; the ngspice fork at its build `18387a277` with KLU and with Sparse, and VACASK; with `-s` and without): 38 modules, 15 with vector branches of their own and 23 with instances of modules that have them, every value against a hand value. At the operating point, with a source of potential at every terminal, the current into each terminal, with one device and with three in parallel, and for six of the modules with 250; or, with a source at one end of an element and a resistance from its other end to the reference node, the potential there. The modules alone: two buses and a loop on a genvar, also in a DC sweep; the example of the standard; a range that falls beside one that rises (`[0:2] p`, `[2:0] q`); a bus and a scalar net on either side of the branch, and a bus alone; parts of buses, a range on the name and bounds by operators; buses of 1, 8 and 64 nets with conductances from 1 uS to 1 S; potential contributions; `V(br[i]) <+ 0;` in a loop, without a condition and under a parameter; and the branch of a bus port, with a range on its name and without. The modules of an instance: a bus and a part against its bus, in place; a concatenation with another net, bits in another order and bits of three buses, tied; one net at every bit; a port that is left open; a part of the port as a terminal, in place and tied; two instances and an array of two; an instance in an instance; a bus of 64 nets, in place against its range and tied; potential contributions; the flow of an element across a tie (-1 uA in each device, as above); paths to elements, read and as the destination of a contribution; the branch of a bus port, read by the module of the instance and by a path alone; and `bank` of the first example with the module `top` above, as they are written here. `ddt` on the elements in AC from 1 Hz to 1 MHz and in time, on ramps of 1 V in 1 ms and in 10 us, and white and flicker noise on elements from 1 Hz to 1 MHz: each for a module alone and for the module of an instance whose port is tied. Where the current into each terminal is compared at the operating point, all terminals differ in potential and all elements of a module in conductance or source (for the branch of a bus port, the conductances at its bits), so that an element at the wrong nets, a wrong sign and a read of the wrong element show. Not so the elements of `bank` with `top` (no sources, the four `bg[i]` alike and at the same nets in both instances); and the two instances of the array are the same elements between the same nets. A potential of zero has neither conductance nor source, but a resistance of its own at its other end; an element with `ddt` has a capacitance of its own in the place of the source, one with noise a noise source. No run has a message of a failure, of a singular matrix or of a stepping, and none has a warning.

What a netlist and the output of a simulator have for such a module, as measured there:
- **The instance line** has one node for each bit of a bus port, at the place of the port, from the lowest index up for both directions of the range (see [Instantiations](#instantiations-port-connections-and-the-messages-of-a-file-that-has-one)): with `inout [0:2] a, b;` it is `n1 a_0 a_1 a_2 b_0 b_1 b_2 mm m=3` in ngspice and `n1 (a_0 a_1 a_2 b_0 b_1 b_2) mm $mfactor=3` in VACASK, for three devices in parallel. The first node of a port `inout [2:0] q;` is `q[0]`, where element 0 of a branch at `q` is at `q[2]`. A line of 65 nodes, a bus of 64 nets and a scalar net, loads in both simulators, and in ngspice in continuation lines as well.
- **The names of the unknowns.** An unknown of the instance `n1` has its name behind `n1#` in ngspice and behind `n1:` in VACASK: `n1#flow(br[1])` and `n1:flow(br[1])` for the flow of an element with a potential contribution, `n1#x1__a[2]` for a net of a bus port that is left open, `n1#flow(x1__bv[0])` for the flow of an element of an instance, `n1#flow(<o[3]>)` and `n1#flow(x1__flow__o__3)` for the flow into a bit of a bus port. A flow is that of one of the devices in parallel. `print all` of ngspice and the raw file of VACASK have these unknowns. Asked for alone, the name is written in double quotes, `print "n1#flow(br[1])"` in ngspice and `save v("n1:flow(br[1])")` in VACASK: without them ngspice reads the call of a function (`Error: no function as n1#flow with that arity.`) and VACASK has a syntax error (`Parser syntax error, unexpected :, expecting ) or ","`).
- **`V(br[i]) <+ 0;` between two bus ports.** VACASK makes one node of the two terminals of an element, and its raw file has a column for one of the two only: such an element is read by its current. ngspice makes no node of two terminals (see [The flow of a potential of zero](#the-flow-of-a-potential-of-zero)): it has both, and a branch of its own for each element with the current of the element, `n1#tie:a[0]:b[0]#branch`. It is the same for an element between a bus port that is tied and one in place in an instance, where the two nets of the element are terminals of the module that has the instance.

Tests: `vector_branch_flow_contributions`, `vector_branch_standard_example`, `vector_branch_scalar_and_ground`, `vector_branch_potential_contributions`, `vector_branch_beside_an_instance`, `vector_branch_ranges_and_names` (each module beside the module with its branches written out, with `-s` and without: the descriptor, the residual of every node and every entry of the matrix, worked out by hand from the elements) and `vector_branch_switch_and_noise` (the descriptor and the numbers of the module with the branches written out), and `vector_branch_not_supported`; `vector_branch_twins` of `hir_lower` (11 pairs with the same MIR); the item trees `test_data/item_tree/vector_branches.va`, `vector_branch_sizes.va` and `vector_branch_ranges.va` (which nets each element joins) and `bus_declared_twice.va` (the nets, which of them are ground, and the range of a bus with a `ground` declaration and of one without a port direction declaration); the errors in `test_data/ui/vector_branch_*.va`, `test_data/ui/branch_bit_errors.va`, `test_data/ui/bus_range_declarations.va`, `bus_range_errors.va`, `bus_range_more_errors.va` and `bus_port_width_mismatch.va` (the range of a bus port and where the rule ends; `bus_range_no_error.va` has what is no error), those of the forms that are not supported in `vector_branch_not_supported` of `hir` (each form with its errors and no other), and those of the name of a vector branch at an instantiation in `elaborate.rs` (`the_name_of_a_vector_branch_is_a_name_of_its_module`).

Tests of what an element is as any branch between two nets, each module beside the twin with its elements written out, with `-s` and without, by hand at two operating points: `vector_branch_mfactor` (two conductances and a source of potential between two buses with `$mfactor` at 1, 3 and 250: the rows of the nets, their residuals and their matrix entries, are those of one device times `$mfactor`, and the row of the flow and the flow are those of one device), `vector_branch_ddt` (a conductance beside a capacitance between two buses, a capacitance from a bus to a scalar net, and `ddt` of the flow of an element to the ground: the reactive residual of every unknown and the reactive part of every matrix entry, element by element), `vector_branch_potential_of_zero` (`V(br[i]) <+ 0;` in a loop, from a bus port to a bus of the module and between two bus ports, with the flow of one element read nowhere, of one read in every instance and of one read under a parameter: the pairs of the descriptor by name and those that the set-up marks, the unknowns of the instance, their residuals and the matrix) and `vector_branch_noise_in_an_instance` (white and flicker noise on the elements of the module of an instance, in place and tied: the library of the text written by hand, the sources of the descriptor by name, the two unknowns that each source is between, and its power at three frequencies with one device and with three).

Tests of a part of a bus as a terminal, of a range on the name and of the branch of a bus port: `vector_branch_part_and_named_range` and `vector_branch_port_branch_of_a_bus_port` (each module beside a twin with the elements written out, or with `I(<t[i]>)` in the place of an element of the port branch, with `-s` and without: the descriptor and the numbers, worked out by hand), `vector_branch_declaration_forms` (the forms compile, and an instance of a module with one has the library of the module written by hand); `vector_branch_grammar_twins`, `port_branch_bus_twins` and `port_branch_scalar_twins` of `hir_lower` (the same MIR); the item trees `test_data/item_tree/vector_branch_parts.va`, `vector_branch_named_ranges.va` and `vector_branch_ports.va` (which nets each element joins, and under which index); the syntax in `test_data/ast/vector_branch_forms.va` and `test_data/syn_ui/vector_branch_forms.va`; the errors in `test_data/ui/vector_branch_part_errors.va`, `vector_branch_range_errors.va`, `branch_bit_expr_errors.va` and `port_branch_bus_errors.va`; and in `hir` `vector_branch_forms`, `port_branch_of_a_bus_port`, `vector_branch_part_of_one_net`, `vector_branch_index_by_path`, `indexed_part_select`, `vector_branch_malformed_terminal`, `vector_branch_bit_of_a_bit`, `port_branch_of_a_part`, `port_branch_of_a_net`, `branch_bit_index_help`, `vector_branch_mistakes_once` (every mistake of a declaration once, in the order that the terminals are written) and `vector_branch_refused_uses` (a use of a branch whose declaration is refused is no error of its own). Tests of the constants: in `hir` `bus_part_bounds_by_operators`, `bus_part_refusals_in_both_places`, `port_bit_index_by_operators`, `replication_constant_by_operators` and `port_constant_refusals` (each operator in each place, and what is no constant with its message), and `vector_branch_part_bounds_by_operators`, `vector_branch_part_bounds_at_a_port`, `vector_branch_bit_index_at_a_port`, `vector_branch_bit_index_at_a_port_of_a_loop` and `vector_branch_replication_constant_by_operators` (each module beside a twin with the constants written as integer literals, with `-s` and without).

Tests of an instance: `vector_branch_in_an_instance` (bus ports in place: each module beside the module written by hand with the vector branches on the parts of the buses, with `-s` and without: the same library, byte for byte, and the residual of every node and every entry of the matrix at two operating points, worked out by hand from the elements), `vector_branch_in_an_instance_tied` (ports that are tied and one that is left open: the library of the tied text written by hand, and the numbers of the module written by hand with the elements on the nets themselves), `vector_branch_in_an_instance_sizes` (buses of 1, 2, 3, 8 and 64 nets, in a port whose range rises and in one whose range falls, in place and tied, with conductances over six decades), `vector_branch_potential_in_an_instance` (the flows of the elements as unknowns, by their names), `vector_branch_refused_in_an_instance` (a bus port without a potential: in place beside the module written by hand, and refused at the instantiation where it would be tied), `vector_branch_in_an_instance_across_a_tie` (the module of *The flow of an element across a tie* and one with an element from a bus port to a scalar port: each has the library of the tied text written by hand and the unknowns of the elements on the nets themselves, and by hand the residual of every unknown and every matrix entry at two operating points; and the flow read by a path from the module that has the instance. Before the change the flow was no unknown, and the test failed at the count of the unknowns), `vector_branch_net_named_refused` (a net of the module that has the instance with the name `refused`: at a port that is tied, at one in place, beside one that is left open, and at a bus port without a potential), `vector_branch_port_branch_element_by_a_path` (an element of the branch of a bus port that only a path reads, at a bus, a part, a concatenation and one net at every bit, through an instance in an instance and with a range on the name: the library of the module written by hand, and the numbers by hand), and the ends of `vector_branch_declaration_forms` and `vector_branch_port_branch_of_a_bus_port`; `hier_paths_vector_branches` (paths to elements, read and as the destination of a contribution, each module against the module written by hand without the instance) and `hier_paths_vector_branches_refused`; `port_flow_instances_port_branches` (the cases of `port_flow_instances` with a bus port, with `I(pd[k])` of a branch of that port in the place of the port access function, against the twin of the case and against the module with the port access function, and cases with a path to an element; with one device and with three in parallel); `vector_branch_instance_twins` of `hir_lower` (the same MIR, which does not hold which nets an element joins or which net a bit is tied to); the errors of a path in `test_data/ui/vector_branch_instance_errors.va`; and in `elaborate.rs` the text that the compiler makes, and the messages: `vector_branch_in_an_instance`, `a_vector_branch_of_a_module_that_is_no_instance_stays_as_it_is`, `vector_branch_at_a_bus_port_without_a_potential`, `a_net_with_the_name_refused_at_a_bus_port_without_a_potential`, `a_net_with_the_name_refused_is_a_net_as_any_other`, `an_element_of_a_vector_branch_of_an_instance_by_a_path`, `an_element_of_the_branch_of_a_bus_port_of_an_instance_by_a_path`, `an_element_of_the_branch_of_a_bus_port_that_only_a_path_reads`, `what_stays_of_a_path_to_an_element_that_its_module_does_not_read` and `a_branch_between_two_nets_of_an_instance_stays_as_it_is`, with the cases of a port branch in `the_flow_into_a_bit_of_a_bus_port_of_an_instance` and of a vector branch in `a_name_of_two_items_is_refused_at_the_instantiation`.

The table model
===============
"Verilog-AMS HDL provides a multidimensional interpolation and lookup function called $table_model." (Verilog-AMS 2023, 9.21) "The data may be stored in a file or as a sequence of one-dimension arrays or a single two-dimensional array." Supported are the sequence of arrays and the file; a single array with two ranges is not.
```verilog
`include "disciplines.vams"
module tabmos(g, d, s);
    inout g, d, s;
    electrical g, d, s;
    // three isolines of the potential at the gate; the second one has one more sample of the one at the drain
    parameter real vgs[0:15] = '{1.0, 1.0, 1.0, 1.0, 1.0,  2.0, 2.0, 2.0, 2.0, 2.0, 2.0,  3.0, 3.0, 3.0, 3.0, 3.0};
    parameter real vds[0:15] = '{0.0, 0.5, 1.0, 2.0, 5.0,  0.0, 0.25, 0.5, 1.0, 2.0, 5.0,  0.0, 0.5, 1.0, 2.0, 5.0};
    parameter real ids[0:15] = '{0.0, 0.318m, 0.453m, 0.498m, 0.5m,  0.0, 0.538m, 0.953m, 1.358m, 1.493m, 1.5m,
                                 0.0, 1.588m, 2.263m, 2.488m, 2.5m};
    analog
        I(d, s) <+ $table_model(V(g, s), V(d, s), vgs, vds, ids, "1L,3LC");
endmodule
```
The call has the inputs first, "ordered from the outermost (slowest changing) variable to the innermost (fastest changing) variable", then an array for each of them and the array of the values, then the control string, which may be left out. "When the data source is a sequence of 1-D arrays the isolines are laid out in conceptually the same way with each array being just as a column in the file format described above. Arrays may be specified directly via the concatenation operator or via array variable names." The samples with one value of the outer input are an isoline; isolines need not have the same samples of the inner input, nor the same number of them.

The module does the look-up itself: the compiled module has the code that sorts the samples, checks them and interpolates. The samples of arrays are a part of the instance; those of a file the module reads itself (see [The samples in a file](#the-samples-in-a-file)). A simulator needs nothing for it: the descriptor of the module has nothing new, and the instance is larger by the samples of the arrays.

The data source, as arrays:
- An array is the name of an array variable or of an array parameter, an assignment pattern (`'{0.0, 1.0, 2.0}`, `'{3{0.0}}`) or a concatenation (`{0.0, 1.0, 2.0}`), of reals or of integers, with one range. All arrays of a call have the same number of elements (`an array of $table_model has 4 elements and the first one has 3`).
- N inputs need N arrays and the array of the values. A sub-string `I` of the control string takes an array out ("Ignore this input column"): `$table_model(V(a), ys, xs, fs, "I,1")` looks up `V(a)` in `xs`. An array that is ignored is still checked.
- "if the user provides the data in random order the system will sort the data into isolines in each dimension": the samples can stand in any order. "If there are two or more data points with the same independent and dependent values, then the duplicates shall be ignored and the tool may generate a warning.": they are dropped, without a warning.
- There are at least two samples for one input, four for two, eight for three (`$table_model has 3 samples for 2 inputs`, when the module is compiled). Whether every isoline has two samples is known when the samples are (see the errors below).

The control string is a string literal: a sub-string for each array of inputs, separated by commas, and after a semicolon the number of the dependent variable, which can only be 1 with arrays (for a file the sub-strings stand for its columns, see below).
- The first character of a sub-string: `1` linear interpolation (the default), `2` quadratic spline, `3` cubic spline, `D` the closest sample, `I` ignore the array.
- Then one character for both ends or two for the low end and the high end: `L` linear extrapolation (the default), `C` constant, `E` error. A sub-string that is empty or missing is `1LL`: "“C,,3” Data is 3D, equivalent to “1CC, 1LL, 3LL”."
- The characters are capitals. Blanks around a sub-string are allowed, as in that example of the standard; a blank inside one is an error (`invalid control string of $table_model: ' ' in the sub-string 1`).

The value:
- Linear interpolation between the two samples around the input; beyond the ends with `L` the straight line of the two samples at that end goes on.
- A cubic spline: "If the user selects linear extrapolation this leads to a natural spline. If constant extrapolation is specified the end point derivative is set to zero thus avoiding a discontinuity in the first order derivative at that end point." An end with `E` is a natural one as well. Beyond an end with `L` the spline goes on as a straight line with the slope it has at the end: "Linear extrapolation extends linearly to the requested point from the endpoint using a slope consistent with the selected interpolation method."
- A quadratic spline: "Quadratic splines are similar to cubic splines, offering more efficient evaluation with generally less favorable interpolation results. Again one should attempt to avoid end point discontinuities, though it is not always possible in this case." The standard has no formula for it. Here it is a parabola between each two samples, and where two parabolas meet they have the same slope: with the slope `z` at each sample and the slope `d` of the straight line between two samples, `z[i+1] = 2 d[i] - z[i]`. That leaves one slope free. An end with `C` has no slope, as for the cubic spline. Of two ends with `C` both cannot have none: the squares of the two slopes sum to the least that they can. Without an end with `C` (`L` or `E`) the spline is the one that bends least (the least integral of the square of its second derivative), which is what the natural cubic spline is among all functions; the spline of the samples in a mirror is then the spline in a mirror. Through (0, 0), (1, 1) and (2, 0) that is `2 x - x^2`; with `2CL` the slopes at the three samples are 0, 2 and -4. Beyond an end with `L` it goes on as a straight line with the slope that it has at the end. Two things to know: a slope that is forced at one end goes through the whole spline with the other sign from sample to sample and does not die out as it does for the cubic spline, so `C` at an end where the samples do not level off makes all of it wavy; and a sample that is off changes the spline everywhere. For smooth samples the spline that bends least comes close to the function as the third power of what is between two samples, and one with `C` at an end where the samples have a slope only as the first power (100 samples of `sin(0.9 x) + 0.2 x` from -5 to 5: the largest error between the ends is 6e-6 for `2`, 2.6e-4 for `2CL`, 4e-4 for `3` and 1e-3 for `1`; with 200 samples 7e-7, 1.3e-4, 1e-4 and 2.5e-4). Another simulator may have another quadratic spline.
- The closest sample: "When the lookup ordinate is equidistant from two bracketing samples the function snaps away from zero." Half way between -1 and 1 neither is farther from zero, and it is the upper one. Beyond an end it is the sample at that end, with `L` as with `C`.
- With several inputs the look-up goes isoline by isoline, as 9.21 describes it: the inner inputs are looked up on the isolines, and the outer input among what the isolines gave. Linear interpolation and the closest sample ask the two isolines around the input, a spline asks every isoline.
- An input that is no number (NaN) gives no number and is no error. An infinite input is beyond the samples: with `C` the value at that end, with `E` the error, with `L` what the straight line has there (an infinite value if it has a slope), and for the closest sample the one at that end. The value then has no derivatives.

The derivatives: the value has the derivatives of the interpolant by the inputs, of every order, exactly: in the Jacobian, under `ddt()` (the capacitance of a charge that comes from a table is the slope of the table) and for `ddx()`. A straight line has its slope, a cubic spline its first, second and third derivative, a quadratic one its first and second, the closest sample none. Where two pieces meet (on a sample of a linear table) the slope is that of the piece above, at the last sample that of the piece below; so it is for the second derivative of a quadratic spline.

When the samples are read. "The state of the data source is captured on the first call to the table model function. Any change after this point is ignored." What the first call is depends on where the values of the arrays come from:
- Samples of the set-up: every value of the arrays is a constant, a parameter, the temperature, or computed from those. They are captured anew after every set-up of the instance: a parameter does not change while a simulation runs, and a simulator that changes a parameter or the temperature sets the instance up again, so the table follows. Where the call stands does not matter: `if (V(d, s) >= 0) i = $table_model(V(d, s), vds, ids);` has samples of the set-up.
- Samples of the evaluation: a value comes from a potential, a flow or the time, or from a variable that is assigned under a condition of the evaluation, as under `@(initial_step)` in the example of 9.21.5. They are captured by the first evaluation of an instance, and nothing that the arrays hold later changes the table, also not a set-up that keeps what the instance keeps between two evaluations (one for another temperature in the middle of a sweep, where no initial step follows). A set-up that starts the instance afresh makes the next evaluation a first one.
- The compiler decides this for each call from where the values come from. A value that is computed under a condition on a potential from parameters only (`if (V(c) > 0) begin if (p > 1) k = 2.0; else k = 3.0; fs[1] = k; ... end`: a value that is chosen there) counts as one of the evaluation.
- For samples of the evaluation the module takes an instance whose memory is zero for one that has no samples yet, as ngspice and VACASK hand it out; samples of the set-up do not rely on that.
- Each call has its own samples, and so has each instance. A call in an analog function has them once for each call of the function, a call in a loop once.

The samples in a file
---------------------
"file_name ::= string_literal | string_parameter": the data source is the name of a file, as a string literal or as a string parameter (a `localparam` too), and after it stands the control string or nothing. A name that is another expression of strings is an error (`the name of the file of $table_model is neither a string literal nor a string parameter`).
```verilog
parameter string tbl = "ids.tbl";
analog
    I(d, s) <+ $table_model(V(g, s), V(d, s), tbl, "1L,3LC");
```
The file:
- "A table of M dependent variables of dimension N are laid out in N+M columns in the file, with the independent variables appearing in the first N columns followed by the dependent variables in the remaining M columns." "Each sample point is separated by a newline and each column is separated by one or more spaces or tabs. Comments begin with ‘#’ and continue to the end of that line. They may appear anywhere in the file. Blank lines are ignored. The numbers shall be real or integer."
- A line may end with a carriage return before the newline, the last line needs no newline, and the mark that an editor may put at the start of a file of UTF-8 is skipped.
- A number is a decimal number as C writes it: a sign, digits with a point among them or without one (`1.` and `.5` too) and an exponent (`1e-3`, `2.5E+6`), in less than 64 characters. A scale factor (`1.5m`), a unit (`2.0V`), `inf`, `nan`, a hexadecimal number and a comma for the point are no numbers (`line 2: '1.5m' is no number`). The point is a point whatever the locale of the simulator has for it.
- All lines have the same number of columns ("thus keeping the input data as a set of data rows all with the same number of points"). Only the columns that the call reads are read as numbers: another column may hold any text without blanks.
- The samples can stand in any order and a sample can stand there twice, as with arrays.
- The name is given to the C library as it is: a name that is not a full path is looked for in the directory in which the simulator runs, not beside the library or the netlist.

The control string has a sub-string for a column of the file, from the first column on. A sub-string with `I` takes its column out, the others are the inputs in their order; an input that has no sub-string is looked up with `1LL` in the column after those that have one. The dependent variables follow these columns, and the number after the semicolon chooses one of them, the first one if it is left out. Table 9-32 of the standard has for `"I,1CC,1CC;3"` "Ignore column 1, linear interpolation and constant extrapolation in all dimensions, interpolation applies to dependent variable 3. There are at least 6 column in the data file." and for `"3,D,I,1;3"` "Cubic spline interpolation in dimension 3, (column 1), closest lookup in dimension 2 (column 2), ignore column 3, and use linear interpolation on the innermost dimension (dimension 1, column 4). Interpolate dependent variable 3 (column 7). This file has at least 7 columns." Without a control string: "Dimensionality of the data is assumed to be N. Column N+1 is taken as the dependent." More sub-strings of inputs than inputs are an error (`the control string of $table_model has 3 sub-strings of inputs for 2 inputs`).

When the file is read. The module reads the file itself, with the C library of the process of the simulator, at the first call of an instance. "The state of the data source is captured on the first call to the table model function. Any change after this point is ignored.":
- An instance keeps the samples that it has from its first call, whatever becomes of the file, also when the file is gone. It takes them anew when the simulator starts the instance afresh (a set-up that does not keep what the instance keeps between two evaluations), and when the name is not the one of its last call (a string parameter that was changed).
- The samples are not in the instance. The instances of a library that read the same bytes from a file of the same name in the same way (the same columns, the same control string) share one copy of the samples, which is sorted and checked once, with the splines of the innermost input computed once. Threads may evaluate instances at the same time.
- The instances that a simulator sets up one after the other, before one of them looks a value up, read the file once: what the first of them reads is the file for all of them, also if the file changes or goes meanwhile. The module counts the set-ups of its instances, and a first call takes what another instance read if no instance was set up since. An instance that is set up after that reads the bytes of the file, and has the copy that is there if they are the same.
- What was read stays in memory until the process of the simulator ends: a run that reads many states of a file keeps each of them.
- A call whose inputs are all parameters is a look-up of the set-up, and the set-up reads the file: once for each instance, as each set-up is counted.
- For a file the module takes an instance whose memory is zero for one that has not read the file yet, as for samples of the evaluation.

A file that is no table is a fatal error of the first call and of every later one, until the instance starts afresh; an instance that starts after the file was mended has the table. The message names the file as the call names it:
```
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': it cannot be opened
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': it has no samples
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': line 4: '2.0V' is no number
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': line 2 has 3 columns and the lines before it have 2
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': line 1 has 2 columns and the call reads the column 3
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': there are less than two samples along an input
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': two samples have the same inputs and different values
$table_model, module 'tm', tm.va:10: the file 'ids.tbl': a sample is not a finite number
```

The errors that are known when the module is compiled (all of them in `test_data/ui/table_model_errors.va`): no input, no data source, a single array, arrays of different lengths, too few samples, an array of strings, an array with two ranges, a control string that is no literal or has a wrong character, more sub-strings than arrays, a number of arrays that does not fit the inputs, a dependent variable other than 1 with arrays, a name of a file that is neither a literal nor a parameter, more than the control string after the name of a file (`$table_model has 2 arguments after the name of the file`), more sub-strings of inputs than inputs, and a call in a constant expression (`'$table_model' is not allowed in constants`).

The errors that are known when the module runs are fatal errors of the evaluation, with the module, the file and the line of the call. The file is named without its directory, so the library is the same wherever its source is compiled and has nothing of the directories of whoever compiled it:
```
$table_model, module 'tm', tm.va:10: there are less than two samples along an input
$table_model, module 'tm', tm.va:10: two samples have the same inputs and different values
$table_model, module 'tm', tm.va:10: a sample is not a finite number
$table_model, module 'tm', tm.va:10: input 1 is 4.5, beyond the samples -2 to 4 at an end that has E in the control string
```
"The minimum data requirement is to have the product of at least two points per dimension", "If there are two or more data points with the same independent values but different dependent values then an error is generated.", "Error extrapolation results in a fatal error being raised." The numbers of the last message have as many digits as tell them apart (`input 1 is 4.000000001, beyond the samples -2 to 4`). Samples that are no table at the first call stay none: the first three errors come again at every call, until the samples are captured anew (after the next set-up for samples of the set-up, after a set-up that starts the instance afresh for the others).

The limits: 16 inputs; 4096 coefficients for a look-up (the product over the inputs of 1 for `D`, 2 for `1`, 3 for `2` and 4 for `3`: six inputs with `3`, seven with `2`); 2^27 numbers (1 GiB) that an instance keeps for a call. Beyond them: `$table_model is beyond the limits of the compiler`. An instance keeps for a call the samples (N + 1 numbers each) and what a look-up needs: for a spline over an outer input that is a number for each isoline and coefficient. For a file the samples are not in the instance; a file has at most 2^27 / (N + 3) samples for N inputs (`the file 'ids.tbl': it has more than 33554432 samples` for one input), and the splines through its isolines at most 2^27 numbers (`a spline through its isolines needs more than 2^27 numbers`).

Not supported: a single array with two ranges as the data source, and a control string that is a parameter. The syntax of the standard has neither: "table_data_source ::= file_name | table_model_array", where a table_model_array is a list of names of arrays, one for each input and one for the values, and the control string is a literal, `"[interp_control[;dependent_selector]]"` (Syntax 9-16). The Python package (`verilogae`) has no instance to keep the samples in and no code for the look-up; a module with `$table_model` was not tried there.

In the simulators (`local-probes/ngspice-ver_55/table-model`, 6750 checks, 2004 of them with files and 1956 with a quadratic spline over an input; the ngspice fork at its commit `846e4bd6a` with KLU and with Sparse, and VACASK; with `-s` and without; the 3378 checks with arrays that were there before the quadratic spline, at the fork's commit `3582c79a4` as well). What a simulator has is held against a third look-up, written in Python with the spline from the full system of its equations:
- the current of a table with one input for 15 control strings at 17 potentials (four of them with `2`), and of one with two inputs for 12 control strings at 30 points (`2,2`, `2,3`, `3C,2` and `1,2CL` among them);
- an operating point that the simulator has to find: a table of two inputs as a transistor behind 1 kOhm (four control strings, `2,2` among them), where the current that the simulator has is the one of the table at the potential that it has;
- the conductance at an operating point (the slope of the table) and, for a charge that comes from a table under `ddt()` (through a cubic spline, and through a quadratic one), the capacitance; under a ramp, the charge that flows in a span of time is the difference of the table between its ends;
- the example of 9.21.5 at operating points, in time, and under a sweep of the temperature (the samples of the initial step stay); samples that are made of the temperature, also in a call under a condition on a potential, at three temperatures in one run and in a sweep (the table follows);
- 400 instances whose samples an instance parameter scales, in ngspice with one thread and with four;
- an end with `E`: no operating point, and the message of the module (`OSDI(fatal) n1: $table_model, module 'tmerr', tm.va:226: input 1 is 4.5, beyond the samples -2 to 4 at an end that has E in the control string`). ngspice then steps the source up to its value, and the message has the input at which the table ends for it (`input 1 is 4.000001119407865`);
- files: the current of a table with one input for 7 control strings at 17 potentials (a file with tabs and with lines that end as on Windows) and of one with two inputs for 5 control strings at 30 points (`2`, `2LC`, `2,2` and `3,2C` among them); a file with a column that is ignored and a second dependent variable; the file `sample.dat` and the two calls of 9.21.5;
- the name of the file as a parameter, on the card of the model and on the line of an instance, with capitals and a blank (`fname="Other One.tbl"`), in ngspice and in VACASK; 400 instances that read two files, in ngspice with one thread and with four;
- a file under a sweep of the temperature (its samples stay); a file that gets other samples while a transient of ngspice is stopped (`stop when time > 1m`, `resume`): the transient ends with the samples that it began with. An analysis of ngspice sets its instances up afresh, so the next analysis has the file as it is then;
- a file that is no table and one that is not there: no operating point, and the message of the module (`OSDI(fatal) n1: $table_model, module 'tfbad', tm.va:319: the file 'bad.tbl': line 2: 'x' is no number`).

In the ngspice fork the samples can stand on the card of the model when the arrays are parameters, `.model m1 tm fs=[3 -1 0.5 2 1 6]` (see [Arrays of parameters](#arrays-of-parameters)); VACASK does not set an array parameter and uses the default values.

What a look-up costs (ngspice, one device, a DC sweep of 200001 points on one thread, which takes 0.70 s without a table): with a table of 50 by 50 samples, linear interpolation, the closest sample and a spline over the inner input add 0.3 us or less for each point of the sweep (a binary search; the spline of each isoline is computed once, when the samples are captured), and a spline over the outer input adds 5 to 6 us (it is built anew through all 50 isolines at every evaluation). A table of 2000 samples of one input adds nothing that the measurement shows. The file with these seven modules, five of 2500 samples and two of 2000 as assignment patterns, compiles in 1.9 s.

What a file costs (ngspice on one thread, 1000 instances of a module with a spline through a file of 100000 samples, 4 MB): the first operating point takes 0.03 s longer than with a file of ten samples (the file is read and sorted, and its splines are computed, once), and each later analysis 1.5 ms longer (the bytes of the file are read once and are found to be the same).

Tests: `table_model_one_input`, `table_model_two_inputs`, `table_model_three_inputs` (every way to interpolate with every way to go on beyond the ends, mixed over the inputs; the example of 9.21.1 is given back exactly), `table_model_error_ends`, `table_model_data_sources` (variables, parameters, patterns, integers, random order, duplicates, an ignored array, a call in an analog function and in a loop, the example of 9.21.5), `table_model_captured_once` and `table_model_samples_of_the_setup` (what a set-up changes and what it keeps, for calls under a condition too), `table_model_inputs_of_the_setup`, `table_model_derivatives` (`ddx()` and the derivative of a derivative), `table_model_third_derivative` (the second and third derivative of a spline, on samples too), `table_model_one_instance` (85 look-ups of one instance, one after the other, of the function and of its derivative), `table_model_no_numbers` (NaN and infinite inputs), `table_model_bad_samples`, `table_model_bad_samples_stay` and `table_model_sizes` (samples of 1e-9 and 1e9, samples 1e-9 apart, 2000 samples). Each holds the value, the flow and the entries of the Jacobian, with `-s` and without, against a second look-up that is written in the test in another way (a tree of isolines, the full system of the spline, numbers that carry their derivatives). The errors: `test_data/ui/table_model_errors.va`. For files: `table_file_one_input`, `table_file_text` (lines that end as on Windows, tabs, comments, no newline at the end, the mark of UTF-8, the ways to write a number, random order, a sample twice), `table_file_standard` (the file and the control strings of 9.21), `table_file_columns` (ignored columns, the dependent variables, several calls of one module for one file), `table_file_splines` (splines through isolines), `table_file_parameter` (the name as a parameter and as a local parameter, and a name that changes), `table_file_captured_once` and `table_file_read_once` (what an instance keeps, when a file is read again, and what instances that are set up together share), `table_file_bad_files` (30 files that are no table, and one that is mended), `table_file_setup` (look-ups of the set-up), `table_file_at_once` (eight threads that start instances at the same time), `table_file_sizes` (a file of many samples, and one of many isolines); `table_model_message_numbers` (the digits of the numbers in a message). For the quadratic spline: `table_quadratic_one_input` (every way to go on beyond the ends, against the second look-up, which has the slopes from the whole system of their equations, and against values that are worked out by hand), `table_quadratic_ends` (an end with `E`, inputs that are no numbers), `table_quadratic_inputs` (two and three inputs: through isolines, of isolines, and with the other ways to interpolate), `table_quadratic_derivatives` (`ddx()` and the derivative of that, on samples too), `table_quadratic_mirror` (the spline of the samples in a mirror is the spline in a mirror), `table_quadratic_sizes` and `table_file_quadratic` (samples of a file, with one, two and three inputs). The part of stdlib.c that reads files also runs natively under the address, undefined-behaviour and thread sanitizers of gcc (not a part of the test suite).

Noise tables
============
"The noise_table() function interpolates a set of values to model a process where the spectral density of the noise varies as a piecewise linear function of frequency." (Verilog-AMS 2023, 4.6.4.3) "The noise_table_log() function interpolates a set of values to model a process where the spectral density of the noise varies as a piecewise linear function of the base-10 logarithm of frequency." (4.6.4.4) Both are supported, with the pairs in a vector or in a file:
```verilog
`include "disciplines.vams"
module shaped(a, b);
    inout a, b;
    electrical a, b;
    parameter real r = 1k;
    parameter real pairs[0:5] = '{1e2, 1e-20, 1e4, 4e-20, 1e6, 1e-21};
    parameter string spectrum = "spectrum.tbl";
    analog begin
        I(a, b) <+ V(a, b) / r;
        I(a, b) <+ noise_table(pairs, "meas");                              // an array parameter
        I(a, b) <+ noise_table_log('{1, 1e-18, 1e6, 1e-24}, "one_over_f");  // an assignment pattern
        I(a, b) <+ noise_table(spectrum, "file");                           // a file
    end
endmodule
```
Before, a call was refused (`function 'noise_table' is currently not supported by OpenVAF`, `noise tables are not implemented`), as it is in upstream's branch `mb-experimental` (its commit `2685a176`). The release v24.0.2mob compiles the three kinds of call, and its module has other noise than the standard gives it (measured in ngspice, the pairs `'{1e2, 1e-20, 1e4, 4e-20, 1e6, 1e-21}` as a noise current into 500 Ohm): `noise_table` is interpolated along the logarithm of the frequency (7.158911e-08 V/sqrt(Hz) at 100 kHz, where the line between the two pairs has 9.546537e-08), `noise_table_log` has the power of the first pair at every frequency (5.000000e-08 at 100 kHz, where the formula has 3.976354e-08), and a call with the name of a file has the pairs that the file has when the module is compiled (the noise is the same when the file is gone afterwards); with no file at that time the module has no noise, and the compiler says nothing.

The call. "noise_table ( noise_table_input_arg [ , string ] )" (Syntax 4-4), "noise_table_input_arg ::= parameter_identifier | parameter_identifier [ msb_constant_expression : lsb_constant_expression ] | string | constant_assignment_pattern" (A.8.2):
- "When the input is a vector it contains pairs of real numbers: the first number in each pair is the frequency in Hertz and the second is the power. The vector can either be specified as an array parameter or an array assignment pattern." The vector is the name of an array parameter with one range, of reals or of integers (see [Arrays of parameters](#arrays-of-parameters)), an assignment pattern (`'{1, 1e-18, 1e6, 1e-24}`) or a concatenation (`{1, 1e-18, 1e6, 1e-24}`). The values of a pattern are numbers and expressions of parameters.
- The temperature can stand in a pattern as well, `noise_table('{1e3, 1e-24 * $temperature, 1e6, 4e-24 * $temperature})`. The syntax of the standard does not have that ("constant_assignment_pattern"); the table is that of the temperature of the instance, and follows it from one analysis to the next.
- "When the input is a file name, the indicated file will contain the frequency / power pairs. The file name argument shall be constant and will be either a string literal or a string parameter." "Each frequency / power pair shall be separated by a newline and the numbers in the pair shall be separated by one or more spaces or tabs." "Comments begin with ‘#’ and end with a newline." A line of the file has two numbers, and ends as on Unix or as on Windows. The module reads the file itself when the simulator runs, at the set-up of an instance, as it reads the file of a table model for a call whose inputs are parameters (see [The samples in a file](#the-samples-in-a-file)); the instances of a library that read the same bytes share one copy, by the same code.
- The second argument is the name of the source, a string literal: "The optional name argument acts as a label for the noise source used when the simulator outputs the individual contribution of each noise source to the total output noise." The descriptor of the module has the source under that name, as it has one of `white_noise()`, and ngspice has the part of the source `"meas"` of the instance `n1` as `onoise_n1_meas`.
- A call can stand as a flow or as a potential, times a number, a parameter or a value of the solution, in a variable that several branches read, under `ddt()`, under a condition (of parameters or of the solution), beside the flow into a port, and in an analog function: in each of these places the module has the noise of the module with `white_noise()` there, with the power of the table at the frequency. Each call has its own pairs.
- Under a condition that depends on the solution the source has the power of the table at an operating point where the call is reached and none where it is not, in one instance from one operating point to the next (a sweep). Pairs that are no table are an error of the evaluation that reaches the call, and of no other.

The power. "Although the user is encouraged to specify each noise pair in order of ascending frequency, the simulator shall internally sort the pairs into ascending frequency if required. Each frequency value must be unique." The module sorts the pairs when an instance takes them: at its set-up, or in an evaluation for a call under a condition that depends on the solution.
- `noise_table`: "noise_table() performs piecewise linear interpolation to compute the power spectral density generated by the function at each frequency between the lowest and highest frequency in the set of values. For frequencies lower than the lowest frequency in the value set, noise_table() returns the power specified for the lowest frequency, and for frequencies higher than the highest frequency, noise_table() returns the power specified for the highest frequency."
- `noise_table_log`: "For a frequency f not specified in the input data, the noise power shall be computed using the two pairs (f1,p1) and (f2,p2) in the input (whether an array or file), where f1 is the largest frequency value in the input data less than f and f2 is the smallest frequency larger than f (that is, f1 < f < f2); the noise power P is computed as: P = pow(10, log(p1) + (log(p2)-log(p1)) * (log(f)-log(f1)) / (log(f2)-log(f1)) )", and beyond the ends as `noise_table`. That is a line where both axes are logarithmic: "The noise_table_log() function produces a straight line on a log-log plot from just two points: `V(out) <+ noise_table_log('{1,1, 1e6,1e-6});`" has 1/f V^2/Hz from 1 Hz to 1 MHz.
- "Contributions to a branch flow quantity using the noise functions of 4.6.4 (white_noise, flicker_noise, and noise_table) shall have the noise power multiplied by $mfactor", "Contributions to a branch potential quantity using the noise functions of 4.6.4 shall have the noise power divided by $mfactor" (6.3.6): three devices as one instance have three times the power of a noise current from a table, and a third of that of a noise voltage, with `noise_table_log` as with `noise_table`.
- "The noise functions are only active in small-signal noise analyses and return zero (0) otherwise.": a call is zero in the equations of every analysis.

Where the standard says nothing, the compiler has these rules:
- One pair is a table: its power at every frequency. An odd number of values in a vector is an error when the module is compiled (`the vector of noise_table has an odd number of values: 3`), and so is a vector without values.
- A frequency that is there twice is an error, also with the same power both times ("Each frequency value must be unique."). A negative frequency is an error, and so is a value that is not a finite number.
- Under `noise_table_log` a frequency of 0 and a negative power are errors: they have no logarithm. A power of 0 is none: between such a pair and its two neighbours the power is 0, which is where the formula goes as that power goes to 0.
- Under `noise_table` a frequency of 0 is a frequency like another, and a negative power is given to the simulator as it is, as `white_noise()` gives one. ngspice and VACASK take the absolute value of each power that a module gives them.
- An array variable is no vector of a call (`the vector of noise_table is an array variable`): its values would be those of an evaluation, and the standard has an array parameter or a pattern. A part of an array parameter, `noise_table(pairs[0:3])`, is not supported: it is a syntax error.

The errors that are known when the module is compiled (all of them in `test_data/ui/noise_table_errors.va`): no argument and more than two, an odd number of values, an array with two ranges, an array variable, a first argument that is neither a vector nor a string (`the first argument of noise_table is neither a vector nor a string`), an array of strings, a name of a file that is a variable or an expression (`the name of the file of noise_table is neither a string literal nor a string parameter`), a name of the source that is no literal (`the name of the noise source of noise_table is no string literal`), a pattern with a potential or a variable in it, and a call in a constant expression.

The errors that are known when the module runs are fatal errors of the module, at the set-up of the instance or in the evaluation that takes the pairs, with the function, the module, the file and the line of the call, and for a file its name (the two below from ngspice, with the module above):
```
OSDI(fatal) n1: noise_table, module 'shaped', shaped.va:10: a frequency is there twice
OSDI(fatal) n1: noise_table, module 'shaped', shaped.va:12: the file 'cols.tbl': line 2 has 3 columns, and a pair is a frequency and a power
```
What is said of a vector: `a frequency is there twice`, `a frequency is negative`, `a value is not a finite number`, and under `noise_table_log` `a frequency of 0 has no logarithm` and `a negative power has no logarithm`. Of a file, these and `it cannot be opened`, `it has no pair`, `line 2 has 3 columns, and a pair is a frequency and a power`, `line 2: 'x' is no number`.

What a simulator needs. Nothing beyond a noise analysis of a module with `white_noise()`: it asks the module for the power of each source at a frequency (`load_noise` of the descriptor), and the module looks the frequency up, with a binary search in the pairs that the instance keeps. The type of the source is `NOISE_TYPE_TABLE` in `noise_source_type`, a value that the header of upstream has as well. `load_noise_params`, which gives the power of a white source and the power and the exponent of a flicker source, gives 0 and 0 for a table: an analysis that makes its noise from those two numbers has nothing for a table. The transient noise of VACASK is such an analysis (read in its `coretrannr.cpp`, which has a case for white and one for flicker noise; not run).

The limits. A vector in an array parameter has at most 2048 pairs (an array parameter has at most 4096 elements). A file has the limit of a file of a table model with one input, by the same code (2^27 / 4 pairs; no file of that size was tried). The Python package (`verilogae`) has no instance to keep the pairs in; a module with a noise table was not tried there. `ac_stim()` is still refused (`function 'ac_stim' is currently not supported by OpenVAF`, `OSDI has no small-signal stimulus that a module could set`).

In the simulators (`local-probes/ngspice-ver_55/noise-table`, 19126 checks; the ngspice fork at its commit `846e4bd6a` with KLU and with Sparse, and VACASK; with `-s` and without). Each case is a circuit of its own: a source behind a resistor without noise, and the module from that node to ground. The noise at the node is read at 40 frequencies from 0.01 Hz to 100 GHz and held against a third look-up, written in Python from the text of the standard:
- a pattern out of order with each of the two functions; an array parameter with its default values and, in ngspice, with other values on the card of the model (`.model m5 ntpar pairs=[300000.0 7e-22 5.0 2e-19 200000000.0 3e-20 1000.0 8e-21]`; VACASK does not set an array parameter), with the function chosen by a parameter in a condition;
- two tables next to white and flicker noise in one module, and in ngspice the part of each of the four sources by its name;
- a table as a noise voltage in series with a resistance; a table times 3, times a parameter and times a potential of the operating point; a table in an analog function; three devices as one instance, for a noise current and for a noise voltage;
- a power of 0 under `noise_table_log`; the two examples of 4.6.4.4 as they are written there;
- files: a name in the module and one on the card of the model (with capitals and a blank, a file with tabs, comments and lines that end as on Windows), the file of 4.6.4.3 with both functions, and a file of 2000 pairs out of order, at the 40 frequencies and at 901 (a hundred in a decade);
- a file that gets other pairs between two analyses of one run of ngspice: an analysis of ngspice sets its instances up afresh, so the second analysis has the file as it is then;
- pairs that are made of the temperature, at three temperatures in one run;
- 240 instances of 12 models at one node, each instance with a factor of its own: in ngspice with one thread and with four and the tables on the cards of the models, in VACASK with the tables in 12 files;
- the table changes nothing in an operating point, an AC analysis and a transient analysis;
- vectors and files that are no table (four vectors on a card in ngspice, eight files in both simulators): no result, and the message of the module (`OSDI(fatal) n1: noise_table, module 'ntname', nt.va:130: the file 'not there.tbl': it cannot be opened`); a frequency of 0 and a negative power under `noise_table`, of which both simulators take the absolute value.

What a look-up costs (ngspice on one thread, one device, a noise analysis of 900001 frequencies, three runs each on a machine that was busy): 0.74 to 0.75 s with white noise and no table, 0.66 to 0.83 s with a table of five pairs, 0.82 to 1.18 s with a file of 2000 pairs and 0.76 to 1.13 s with a file of 200000 pairs. The measurement does not tell a table from none: less than 0.5 us for each frequency.

Tests: `noise_table_values` (a vector in the call: in order and not, a single pair, integers, a concatenation, a power of 0, a pair in front of one with a power of 0; the source in the descriptor), `noise_table_standard` (the two calls of 4.6.4.4 with values that are worked out by hand), `noise_table_data_sources` (an array parameter and a pattern of parameters, also for an instance that is set up again; a call under a condition, two calls, a call with a factor, a call in an analog function, a pattern with the temperature), `noise_table_twins` (eight shapes of statements, each against the module that has `white_noise()` with the power of the table at that frequency: the same sources between the same nodes with the same powers, with one device and with three as one instance), `noise_table_one_instance` (a call under a condition on a potential, in one instance that is evaluated at seven operating points one after the other: a vector, a pattern with a parameter, a file, and pairs that are no table), `noise_table_files` (the file of 4.6.4.3, comments, tabs and lines that end as on Windows, a name that is a parameter, a file that has other pairs at the next set-up), `noise_table_bad_tables` (the fatal errors, and an instance with a table after one with none), `noise_table_not_compiled`, `noise_table_other_analyses`, `noise_table_descriptor` (the type of the source, and what `load_noise_params` gives) and `noise_table_sizes` (300 pairs over fifteen decades of frequency and twenty-four of power, as an array parameter and in a file), each with `-s` and without; the errors in `test_data/ui/noise_table_errors.va`.

Instantiations: port connections, and the messages of a file that has one
=========================================================================
"One way to connect the ports listed in a module instantiation with the ports defined by the instantiated module is via an ordered list—that is, the ports listed for the module instance shall be in the same order as the ports listed in the module definition." (Verilog-AMS 2023, 6.5.4). The second way is by name (6.5.5): "The name of port shall be the name specified in the module definition.", "The name of port cannot be a bit select or a part select.", "The port expression is optional so the instantiating module can document the existence of the port without connecting it to anything. The parentheses are required.", "The two types of module port connections can not be mixed; connections to the ports of a particular module instance shall be all by order or all by name." And "When a module is instantiated, all of its ports need not be connected." (6.5.6)

```
leaf x1(a, b);                                    // by order
leaf x2(.n(b), .p(a));                            // by name
leaf x3(a);  leaf x4(a, );  leaf x5(.p(a), .n()); // n is not connected
bus2 x6(w, b);  bus2 x7(.c(b), .d(w[0:1]));       // a bus port: a bus, or a slice of one
```

A module that instantiates another one is flattened as a text before it is compiled, and that text has no instantiation. What was wrong with a list of connections was lost with it, and the file compiled. For `module leaf(p, n)`:

- `leaf x1(a, b, c);` connected `a` and `b` and dropped `c`. Now: `instance 'x1' of module 'leaf' has 3 port connection(s), but 'leaf' only declares 2 port(s)`.
- `leaf x1(.p(a), .q(b));` left `n` open. Now: `module 'leaf' has no port named 'q' (instance 'x1')`.
- `leaf x1(a, .n(b));` and `leaf x1(.p(a), b);` dropped the connection by order. Now: `instance 'x1' of module 'leaf' connects its ports by order and by name`.
- `leaf x1(.p(a), .p(c), .n(b));` took the last one. Now: `port 'p' of module 'leaf' is connected more than once (instance 'x1')`. The standard has no sentence for this; it is an error here because one of the two connections would be dropped.
- What the parser did not understand of an instantiation was dropped as well: `leaf x1(a, b` without its parenthesis and semicolon, `leaf x1(.p a, .n(b));`, `leaf #(.g 2m) x1(a, b);` and `bus2 x1(.d[0](a), .c(b));` compiled. Now each is `unexpected token ...` at its place.

What holds:

- The ports are those of the header of the module, in its order, and a bus port is one port. The two errors that existed before (a count that differs, an unknown name) were only seen in a file with another error of an instantiation, and the second took the bits of a bus for its ports.
- A list by order may be shorter than the list of ports, an empty place in it leaves a port out (`leaf x1(, b);`), and a list by name may name fewer ports. A port that is not connected is a node of the instance (`x1__open__n`), connected to nothing else. A list that is longer than the list of ports is an error.
- The terminals of a bus port stand at the place of the port, from its lowest index up, for both directions of its range: `inout [1:0] w;` and `inout [0:1] w;` both give the terminals `w[0]`, `w[1]`.

What a port is connected to. "The port expression shall be the name used by the instantiating module and can be one of the following: — a simple net identifier — a scalar member of a vector net or port declared within the module — a sub-range of a vector net or port declared within the module — a vector net formed as a result of the concatenation operator" (6.5.5), and "A scalar port can be connected to a scalar net and a vector port can be connected to a vector net or concatenated net expression of the matching width. In other words, the sizes of the ports and net need to match." (6.5.7.1). For `module bus4(d, c)` with `inout [3:0] d;`, `module in4(d, c)` with `input [0:3] d;`, the nets `a`, `b`, `c`, `e` and the bus `electrical [1:0] w;`:

```verilog
bus4 x1({a, c, w}, b);                // a bus is its bits: four nets
bus4 x2(.c(b), .d({w[0], e, a, c}));  // bits of a bus, by name
bus4 x3({w[0:1], {e, {a}}}, c);       // a part of a bus, concatenations inside
in4  x4({2{a, c}}, b);                // a replication, at an input port
in4  x5({{2{e}}, {0{a}}, w}, b);      // a replication of zero copies is left out
leaf x6({a}, {w[1]});                 // one net for a scalar port
```

- The leftmost net of the concatenation is the leftmost bit of the port as it is declared, which is how a bus and a part of a bus are connected: `{a, c, w}` at `inout [3:0] d;` is `a` at `d[3]`, `c` at `d[2]`, `w[1]` at `d[1]`, `w[0]` at `d[0]`, and at `input [0:3] d;` it is `a` at `d[0]`. A bus between the braces is its bits in the order of its range, a part of a bus its bits in the order that is written (`w[0:1]` is `w[0]`, `w[1]`).
- The concatenation has as many nets as the port has bits: `bus4 x1({a, c}, b);` is `width mismatch connecting '{a, c}' (2 nets) to bus port 'd' (4 bits)`. A concatenation of one net connects a scalar port.
- A replication is "preceded by a non-negative, non-x and non-z constant expression, called a replication constant", and "Unlike regular concatenations, expressions containing replications shall not appear on the left-hand side of an assignment and shall not be connected to output or inout ports." (4.2.13): `bus4 x1({4{a}}, b);` is `'{4{a}}' has a replication and cannot be connected to the inout port 'd': a replication is connected to an input port only`. "A replication with a zero replication constant is considered to have a size of zero and is ignored. Such a replication shall appear only within a concatenation in which at least one of the operands of the concatenation has a positive size.": `in4 x1({0{a}}, b);` is `the concatenation '{0{a}}' has no net to connect to port 'd'`.
- The replication constant is made of integer literals and integer operators (`{1+2{c}}`; which operators, and what is said of what is none: *A constant of a declaration and of a port connection* in [Vector branches](#vector-branches)). A parameter is a constant too, and has its value when the simulation is set up, while the nets of a port are known when the module is compiled: `{K{a}}` is refused with a message that says so.
- A concatenation "should not be confused with the assignment pattern '{ }" (4.2.13): `bus4 x1('{a, c, e, w[0]}, b);` is refused as one. What stands between the braces is a net, a bus, a bit or a part of a bus, a concatenation or a replication: a number, an expression and a probe are not (`'a + c' in the concatenation '{a, c, e, a + c}' is not a net`).

The sizes match for a net and for a bus as well ("the sizes of the ports and net need to match"). `bus4 x1(a, b);` with the net `a` is `width mismatch connecting 'a' (1 net) to bus port 'd' (4 bits)`, `bus4 x1(w, b);` with the bus of two bits is `width mismatch connecting 'w' (2 nets) to bus port 'd' (4 bits)`, and `leaf x1(a, w);` is `the bus 'w' has 2 bits and cannot connect to scalar port 'n'`. A bus of one bit is of the size of a net, at a scalar port and at a bus port.

Before, a net at a bus port was tied to every bit of the port without a word: `bus4 x1(a, b);` compiled, and in ngspice 10.001 mA left `a` at 1 V, which is the four conductances of 1, 2, 3 and 4 mS of `bus4` side by side. A range that was forgotten in the declaration of a net (`electrical d;` for `electrical [3:0] d;`) made that circuit. One net at every bit is written `{a, a, a, a}`, or `{4{a}}` at an input port. A bus at a scalar port was an error of the flattened text (`'w' requires a bit-select [i]` at a line of `FILE__elaborated.va`).

An array of instances. "The instantiations of modules can contain a range specification. This allows an array of instances to be created." (6.2.2); the standard has no sentence on how the instances of an array are connected, and this is what holds here. `leaf x[0:1](w, b);` is the two instances `x[0]` and `x[1]`. A net is connected to the port of each instance, and so is what is written for a bus port (a bus, a part of a bus, a concatenation). A bus at a scalar port has one bit for each instance, the lowest bit for the instance with the lowest index: `w[0]` for `x[0]`, `w[1]` for `x[1]`. A bus of another size is refused: `leaf x[0:2](w, b);` is `the bus 'w' has 2 bits and cannot connect to scalar port 'p' of 3 instances: a bus at a scalar port of an array of instances has one bit for each instance` (before: errors of the flattened text). The range is made of integer literals, and one below zero is allowed: the names of the instance `x[1]` start with `x_1__`, those of `x[-1]` with `x_m1__` (before, `leaf x[-1:0](w, b);` was `unexpected token '-'` at a line of the flattened text, for a name with a minus sign).

Two limits:

- A concatenation is not split over the instances of an array. `leaf x[0:1]({a, c}, b);` is refused; `bus4 x[0:1]({a, c, e, w[0]}, b);` connects the four nets to the bus port of each instance.
- A module that selects a bit of its bus port with a genvar or a constant expression (`d[i]` in a loop) has the port connected to the bits of one bus, in its order or against it (`v`, `{v[3:2], v[1], v[0]}`, `{v[0], v[1], v[2], v[3]}`), or to one net at every bit (`{a, a, a, a}`). With another concatenation it is refused: `bus port 'd' of instance 'x1' (module 'loop4') is connected to nets that are not the bits of one bus in their order, here or further up, and 'd[i]' selects a bit of it with an index that is not an integer literal: connect the port to a bus or to a net`. A port that is a bus of the instance for a vector branch of its module, tied or left open, is not refused: the bit is a bit of that bus (see *In an instance* in [Vector branches](#vector-branches)).

Before, none of these connected: 19 instantiations with a concatenation and three with one of 8, 64 and 300 nets were errors (`type mismatch: expected value but found net reference`, `unexpected token ':'; expected ']'`, `'w' requires a bit-select [i]`).

What is no net. A port is connected to a net of the module that has the instance, and anything else is refused once, at the connection:

```
error: 'K' is a parameter of module 'top', not a net
   --> top.va:40:16
   |
40 |     leaf x1(a, K);
   |                ^
error: failed to compile top.va
```

and so for a variable, an array variable, a branch, a function, a genvar, a named event, an instance (`'x2' is an instance of module 'top', not a net`) and a named block, for a number, an expression, a probe and a string (`'V(c)' is not a net: a port is connected to a net, to a bit or a part of a bus, or to a concatenation of these`), for a bit that the bus does not have (`'w[2]' is outside the declared range of 'w'`) and for a bit of what is no bus (`'c[0]' does not name a bit of a bus`). The index of a bit is made of integer literals and integer operators (`w[1-1]`); `w[K]` with a parameter is refused (`the index of 'w[K]' is not made of integer literals and integer operators: the bit that a port is connected to is known when the module is compiled`). The bounds of a part of a bus are made of them as well (`w[1-1:1]`); which operators these are, and what is said of what is none: *A constant of a declaration and of a port connection* in [Vector branches](#vector-branches).

Nets that are not declared. "Nets can be used in structural descriptions without being declared. In this case, the net’s discipline and domain binding will be determined by discipline resolution (see 7.4 and Annex F)." (3.6.5), and "Verilog-AMS HDL supports undeclared interconnects between module instances when describing hierarchical structures. That is, a signal appearing in the connection list of a module instantiation need not appear in any port declaration or discipline declaration (see 7.4)." (6.5.7.2)

```verilog
module top(a, b);
    inout a, b;
    electrical a, b;
    leaf x1(a, mid), x2(mid, b);   // mid is a net of top
endmodule
```

(Measured in ngspice with 1 mS from `p` to `n` in `leaf`: 0.5 mA from `a` to `b` at 1 V.)

- A name of a port connection that the module does not declare is a net of the module, alone or between the braces of a concatenation. It is one net: `mid[0]` is `'mid[0]' does not name a bit of a bus`, and at a bus port it is a width mismatch. In a module that is instantiated it is a net of each instance, as a net that is declared is.
- Its discipline is that of the ports that it is connected to: "If all the nets are of the same discipline, no rule is needed; that discipline becomes the resolved discipline of the net." (7.4.1). For ports of several disciplines the standard has the connect statement with `resolveto` ("if multiple compatible disciplines are connected to the same net via multiple ports only one discipline can be assigned to that net. This is controlled by the resolveto form of the connect statement"), and this compiler reads no connect statement: `'n1' is not declared in module 'top', and the ports that it is connected to have the disciplines 'electrical' and 'thermal': which of them the net gets is said by a connect statement with resolveto, and this compiler reads none. Declare the net`.
- It is a net of the port connections, "in structural descriptions". A module that reads it in its analog block as well (`V(mid)`) has to declare it: `'mid' was not found in the current scope`.
- A name that is misspelled is such a net too, connected to nothing else. The compiler therefore names every net that is used without a declaration, with the lint `undeclared_net` (L022), a warning by default:

```
warning[L022]: net 'mid' is not declared in module 'top'
   --> top.va:10:16
   |
10 |     leaf x1(a, mid), x2(mid, b);   // mid is a net of top
   |                ^^^ a net of its own, of the discipline of the ports that it is connected to
   |
   = help: a name of a port connection that the module does not declare is a net of the module (Verilog-AMS 2023, 3.6.5), and so is a name that is misspelled; declare 'mid' to say that it is meant
   = undeclared_net is set to warn by default
     use a CLI argument or an attribute to overwrite
```

  `--allow undeclared_net` turns it off for a file that uses such nets on purpose, and so does `(* openvaf_allow = "undeclared_net" *)` in front of the module; `--deny undeclared_net` makes it an error (no library, exit status 65).

Before, such a name was written into the text of the instance and was not found there (the nine lines of errors of the BSIM4 example below), and for two commits (`bd2c9ef5`, `f7ad2aeb`) it was refused at the connection. `` `default_nettype `` is read and changes nothing (measured with `none` and with `wire`: the same warning, the same library). The directive is one of IEEE 1364, whose text is not at hand; `--deny undeclared_net` asks from the command line that every net be declared.

Disciplines. "It shall be an error to connect incompatible continuous disciplines together." (7.4.3); which disciplines are compatible is said in 3.11.1 ("Potential Incompatibility Rule: Disciplines with incompatible potential natures are incompatible.", "Flow Incompatibility Rule: Disciplines with incompatible flow natures are incompatible."), and the compiler applies it to the two nets of a branch already. A net of the discipline `thermal` at a port of the discipline `electrical` is `'t' has the discipline 'thermal' and port 'n' of module 'leaf' the discipline 'electrical': the two are not compatible`, at the connection. Before, it was `nodes 'a' and 't' of branch '(a,t)' have incompatible disciplines!` at a line of `FILE__elaborated.va`. Disciplines that differ and are compatible connect: a net of the discipline `electrical` at a port of the discipline `voltage` (the potential `Voltage` alone), as 3.11.1 has it for `electrical` and `sig_flow_v`.

A net without a flow at a port with one. "As a result of port connections of analog nets, a single node may be bound to a number of nets of different disciplines. If a node is bound only to disciplines which have potential nature only, current contributions to that node are not legal." (1.3.4) A node that is also bound to a port of a discipline with a flow has the flows that the module of that port contributes:

```verilog
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ 1m * V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    voltage v1;
    leaf x1(a, v1), x2(v1, b);
endmodule
```

- The port is a net of the instance, with the discipline of the port, and a potential of zero ties it to the net that it is connected to: in the text that the compiler makes of `top`, `electrical x1__n;` and `analog V(x1__n, v1) <+ 0;`, with the contribution of the instance as `I(a, x1__n) <+ 1m * V(a, x1__n);`. The two are one node, by the node collapsing of OSDI: the simulator has the node `v1` and none for the port (measured in ngspice and VACASK, also where the net is declared below the instance).
- It is so for a port of a discipline with a potential and a flow at a net of a discipline that has a potential of the same nature and no flow: `electrical` at `voltage`, `rotational` at a discipline with the potential `Angle` alone (the tie is `Theta(s1__n, t1) <+ 0;`). It is decided by the two declarations, also where the module of the port contributes no flow.
- A bus port is a bus of the instance (`electrical [0:1] x1__d;`), with a tie for every bit, so that a bit which a genvar selects stays a bit-select. A bit, a part, a concatenation with nets that have a flow, the scalar port of an array of instances, a terminal of the discipline `voltage`, and a module in between whose own ports have the discipline `voltage` are connected the same way.
- A flow that a module contributes to its own net of the discipline `voltage` stays an error (`voltage v1; analog I(a, v1) <+ ...;`: "invalid destination for branch contribution"), also where an instance is connected to that net.

Before, `leaf x1(a, v1);` was refused: the contribution of the instance was written with the net `v1`, which has no flow, and the error was "invalid destination for branch contribution" at a line of `FILE__elaborated.va`.

Not done: a net of a discipline with a flow alone (`current`) at a port with a potential and a flow. The module of the port reads a potential that the net does not have: `illegal access of branch '(a, c1)'` at a line of `FILE__elaborated.va`. The tie needs a potential on both nets.

Tests: `signal_flow_potential_only_nets` (13 modules with `-s` and without: the nodes of the descriptor, the pair of each net of a port and its mark after the set-up, the nodes of the simulation and the current at every node), `signal_flow_other_natures` (a net with the nature `Angle` at ports of the discipline `rotational`), `signal_flow_own_flow_is_refused`, and in `hir` `a_port_with_a_flow_at_a_net_without_one` (the text that the compiler makes). In ngspice with KLU, ngspice with Sparse and VACASK: 336 checks in `local-probes/ngspice-ver_55/signal-flow` (23 models, among them signal flow blocks that drive such a net, a capacitance at 159 kHz, three modules in each other, and chains of 8, 64, 300 and 1000 instances).

Before, the name was written into the text of the instance, and the errors were those of that text: one for each place where the instance uses the port, at a line of `FILE__elaborated.va`. Measured with the compiler of this change before the check was in it: `leaf x1(nosuch, b);`, `leaf x1(K, b);` and `leaf x1(w[K], b);` gave two errors each at line 158 of that text; `bsim4va m1(drain, g, s, b);` behind the 12594 lines of `integration_tests/BSIM4/bsim4.va`, in a module with the nets `d`, `g`, `s` and `b`, gave nine lines (five `'drain' was not found in the current scope`, three `invalid destination for branch contribution` and the line that sums up), at lines such as 23287 of the flattened text. With the check it was one error at line 12599 of the file, under `bsim4va m1(drain, g, s, b);`; now `drain` is a net of its own, the file compiles and the warning of the lint `undeclared_net` is at that line.

What cannot be connected is said with its place in the file as it was written, as the diagnostics of the compiler are, once for each connection and once however many instances the module with the connection has. One refusal is said more often: a vector branch at a bus port without a potential that would have to be tied (see [Vector branches](#vector-branches)) is said at the instantiation, and again at the instantiation of each module around it that has an instance of the module with the connection (there for the instance `'y1.x1'`). Such a file is an error of the source: the exit status is 65, as for a diagnostic (it was 1), and no library is written. The two refusals that are not about one connection have no place and name the instance or the modules: the bus port with a computed index above, and a module that follows another `` `default_transition `` than the module that has its instance.

The messages of a file with an instantiation are those of the file as it was written:

- A file with an error is not flattened, so that every error is reported once and at its place. Before, the place was one in the flattened text (`FILE__elaborated.va:162:25` for line 25 of the file; that text is not on disk), and an error in a module that is instantiated was reported once for the module and once more for each instance.
- A warning is reported once and at its place too: the warnings are those of the file as it was written, and those of the flattened text are left out. The summary lines name the file, and no longer the flattened text.
- What is an error can depend on `-s` (`$random` without a type string is one only without it), so the file is looked at again when that option is set.
- An error that the file as written does not have and the flattened text has still names that text. The one that was known, a net of a discipline without a flow (`voltage a;`) at an `electrical` port of a module that contributes a current to that port, is none now (see above); a net of the discipline `current` at such a port is one.

Macros in a file with an instantiation. The flattened text is the text of the modules after the preprocessor, read once more. The preprocessor dropped the blank behind the call of a macro and behind an argument in the text of a macro. The tokens were right, the text was not: with the parameter macro of the CMC models

```verilog
`define MPRcc(nam,def,uni,lwr,upr,des) (*units=uni, desc=des*) parameter real nam=def from[lwr:upr];
`MPRcc(g,1.0,"S",0.0,10.0,"conductance")
```

the text was `parameter real g=1.0from[0.0:10.0];`, in which `1.0f` reads as a number with a scale factor. A file that compiled alone failed with `unexpected token identifier; expected 'exclude' or 'from'` at a place in `FILE__elaborated.va` as soon as it had an instantiation; `` `T `N; `` with `` `define T real `` and `` `define N x `` was `realx;`. Now the blanks and comments behind the call of a macro and behind an argument stay in the text, so that the text reads as its tokens. A file without an instantiation is compiled from the tokens and is what it was.

Tokens that no blank separates. Where the tokens that a macro leaves stand against others with nothing between them, the text read as other tokens: `` `TYPE`VAR; `` with `` `define TYPE real `` and `` `define VAR y `` was `realy;`, and with

```verilog
`define G 2.0m // the conductance
...
    y = `G*V(p, n);
```

the comment of the macro took in the rest of the line, `*V(p, n);`. A `` `define `` with a text and a comment behind it is in 10 of the 26 model folders of the integration tests (counted in their text). Now the preprocessor makes a blank between two such tokens where they would read as something else, and a newline behind a comment to the end of the line that ends the text of a macro; see [Compiler directives](#compiler-directives).

Tests: `instances_ports` (19 lists that keep the rules, with `-s` and without: the nodes of the descriptor and the currents at every node), `instances_port_errors` (15 that do not compile), the UI test `instance_port_errors.va`, and in `hir` `port_connection_errors_are_reported`, `syntax_errors_of_an_instantiation_are_reported`, `errors_are_reported_against_the_source`, `warnings_are_reported_against_the_source`, `the_options_decide_again` and `macros_of_a_flattened_file_keep_their_blanks`. Checked in ngspice with `-s` and without: 100 checks in `local-probes/ngspice-ver_55/instance-ports` (16 circuits by their currents, 15 lists that are refused with one error at their line, three errors elsewhere in the file). For what a port is connected to: `instances_concatenations` (17 concatenations by the currents at every node and 17 that are refused with their message, with `-s` and without), `instances_not_a_net` (15 connections to what is no net: the message, once, at the line of the connection in the file as it was written, no library), `instances_implicit_nets` (six circuits with nets that are not declared by the currents at every node, two refusals), the lint through the command line in `undeclared_net_lint` of the driver (six sets of flags), `instances_sizes` (five arrays of instances by the currents at every node, seven sizes that do not match), the exit status in `exit_status` of the driver, and in `hir` `concatenation_connects_a_bus_port`, `replication_connects_an_input_port`, `invalid_concatenations_are_refused`, `concatenations_resolve_through_parent_bindings`, `computed_index_of_a_concatenated_bus_port`, `concatenations_of_many_nets` (1 to 257 nets), `concatenation_and_an_array_of_instances`, `what_is_no_net_is_refused_at_the_connection`, `a_net_that_is_not_declared_is_a_net`, `incompatible_disciplines_are_refused_at_the_connection`, `the_sizes_of_a_port_and_of_its_connection_match` and `port_connection_refusals_have_their_place`. Checked in ngspice with `-s` and without: 306 checks in `local-probes/ngspice-ver_55/concat-ports` (19 circuits with a concatenation, five with an array of instances, one with a net at every bit and three with a concatenation of 8, 64 and 300 nets by their currents; 19 concatenations, 8 sizes that do not match and 30 connections to what is no net or to a net of a discipline that is not compatible, refused with their message at their line and status 65; five circuits with nets that the check lets through; 15 circuits with nets that are not declared, by their currents and their warnings: between instances, by name, in a concatenation, at an array of instances, in a module in between, three levels deep in arrays of instances, thermal nets, a chain of 8, 64 and 300 instances through 7, 63 and 299 such nets).

The names of an instance
========================
"Inside any module, each module instance and named begin-end block define a new branch of the hierarchy." "Each node in the hierarchical name tree is treated as a separate scope with respect to identifiers. A particular identifier can be declared only once in any scope." (Verilog-AMS 2023, 6.7) "An identifier shall be used to declare only one item within a scope." (6.8)

The compiler writes the items of an instance into the module that has it, each with the name of the instance and two underscores in front of its own name. These are the names that a simulator has for the nodes and the parameters:

| in the file | in the compiled module |
|---|---|
| the net `mid` of the instance `x1` | the node `x1__mid` |
| the parameter `g` of the instance `y` of the instance `x1` | the parameter `x1__y__g` |
| the parameter `g` of `x[0]` and of `x[-1]`, of the array of instances `x[-1:0]` | `x_0__g` and `x_m1__g` |
| the port `n` of the instance `x1`, left open | the node `x1__open__n` |

Four things were not as the sentences above have them.

**A named block.** The named block of an instance kept its name, so two instances of a module with a named block were two blocks of one name in the module that has them:

```verilog
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog begin : blk
        real loc;
        loc = g * V(p, n);
        I(p, n) <+ loc;
    end
endmodule
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    leaf x1(a, b);
    leaf x2(a, c);
endmodule
```

was `'blk' was already declared in this scope`, at a line of `FILE__elaborated.va`, a text that is not on disk. So was one instance of `leaf` in a module with a block `blk` of its own. Now the block of an instance is a block of the instance (`x1__blk`), with its variables and the blocks inside of it, and a path into it in its module (`blk.loc`) is one into the block of the instance.

**The name of an attribute.** The names of the module of an instance are replaced as whole words in its text, and the name of an attribute was taken for one of them. In a module with a parameter `type`, the attribute `(* type = "instance" *)` of every parameter became `(* x1__type = "instance" *)`, which says nothing, and the instance parameters of the module were model parameters of the module that has the instance. With a parameter `desc`, every description was lost the same way. `integration_tests/MVSG_CMC/mvsg_cmc.va` has a parameter `type` and four instance parameters (`w`, `l`, `ngf`, `dtemp`). As the instance `x1` of another module, with `n1 d g 0 0 m x1__w=200e-6` in the netlist: ngspice said `unknown parameter (x1__w)` and ran nothing (measured with this rule switched off in the compiler of this change), and now runs the operating point. The name of an attribute is the name that follows `(*` and the one that follows a comma of the list ("attr_spec ::= attr_name [ = constant_expression ]", Syntax 2-4), and stays as it is written.

**Two items with one name.** An item of the module that has the instance can have the name that an item of the instance gets, and so can an item of another instance. By the sentences above the file has no error. Before, it was refused as an error of the flattened text (`multiple discipline declarations for net 'x1__mid'`, `'x_0__g' was already declared in this scope`, one for every such name). Now it is refused at the instantiation, in the file as it was written, once for what has the name and with both items:

```
error: net 'mid' of instance 'x1' (module 'kinds') and net 'x1__mid' of module 'top' both have the name 'x1__mid' where the instances are flattened: rename the instance or that item of the module
   --> top.va:93:11
   |
93 |     kinds x1(a, b);
   |           ^^^^^^^^
```

In the table `kinds(p, n)` is a module with a net `mid`, a parameter `g` and a named block `blk`, among other items:

| the items of `top` | the two items |
|---|---|
| `electrical x1__mid;` `kinds x1(a, b);` | net `mid` of instance `x1`, net `x1__mid` of module `top` |
| `kinds x1(a, b);` `analog begin : x1__blk ... end` | block `blk` of instance `x1`, block `x1__blk` of module `top` |
| `kinds x_0(a, b);` `kinds x[0:1](c, b);` | net `mid` of instance `x[0]`, net `mid` of instance `x_0` |
| `mid2 x1(a, b);` `kinds x1__y(a, c);`, where `mid2` has the instance `y` of `kinds` | net `mid` of instance `x1__y`, net `mid` of instance `x1.y` |
| `deep x1(a, b);` `kinds x1__y(a, c);`, where `deep` has the net `y__mid` | net `mid` of instance `x1__y`, net `y__mid` of instance `x1` |

A name that a named block of `top` declares is held against these names as a name of `top` is: `real x1__seen;` in a block `own` of `top` beside an instance `x1` with a variable `seen` is `variable 'seen' of instance 'x1' (module 'leaf') and variable 'x1__seen' of block 'own' of module 'top' both have the name 'x1__seen' ...`. Before it compiled, and the block had its own variable; a path into the instance that is written inside of such a block read the item of the block, without a word (`x1.g` beside `real x1__g;`, see [An array parameter of an instantiated module](#an-array-parameter-of-an-instantiated-module)).

That such a file is refused is a limit of this compiler and no rule of the language. The names of the compiled module are plain names, and a netlist sets a parameter by one of them (`x1__g`): a second item of that name would have to get another one, and which of the two the netlist means would depend on the rest of the file. Two items of instances that are both inside of one instance are two items of the module of that instance, and are said once, where that module has its instantiations.

**The net of a port that is left open.** Its name is `open__` and the name of the port, behind the names of the instances. The module of the instance can have an item of that name, and so can what is written into the module before it; the user has no instance to rename then. The net gets underscores at its end until nothing has the name: `x1__open__q_` where the module of `x1` has a net `open__q` beside the port `q`, `x1__open__q_0__` for the bit `q[0]` of a bus port beside a port `q_0_`. Before, each was `multiple discipline declarations for net ...` in the flattened text. A bus port that is left open and is a terminal of a vector branch of its module has no such nets: it is a bus of the instance (`x1__a`, with the nets `x1__a[0]` and so on; see *In an instance* in [Vector branches](#vector-branches)).

Not done:

- An item of an instance that gets the name of the net of an open port of an instance that is written before it (`vee x1(a);` `kinds x1__open(a, c);`, where `vee` has the port `v` and `kinds` a variable `v`) is refused as two items with one name. In the other order the net gives way.

Tests: `instance_names_scopes` (13 lists of items with `-s` and without: the nodes of the descriptor and the current at every node, among them two and three instances of a module with a named block, a block of that name in the module itself and in a module that is an instance, a path into a block, the nets of open ports), `instance_names_attributes` (the description, the units and the kind of the parameters of an instance are those of its module), `instance_names_collisions` (21 files that are refused: both items, one message, the line of the instantiation, no library), `instance_names_generated` (24 files with `-s` and without, more with `INSTANCE_SEEDS`: up to six modules with instances of each other and names that can be those of other instances; a file is refused for a name that two items have and for no other, and the others have the nodes and the currents of their instances), and in `hir` `names_of_an_instance` and `a_name_of_two_items_is_refused_at_the_instantiation` (the text that the compiler makes, and the messages). A run of the last one with 300 files and up to 300 instances (`INSTANCE_SEEDS=300 INSTANCE_LIMIT=300`): 234 files compile and 66 are refused, with `-s` and without, each as the reference has it; 15 of the files have more than 100 instances where they are flattened, the largest 298, and the deepest has six levels. In ngspice with KLU, ngspice with Sparse and VACASK: 330 checks in `local-probes/ngspice-ver_55/instance-names` (15 cases, two of them with a parameter of an instance set from the netlist on the model and on the instance, and five files that are refused). The 112 libraries of the models of `integration_tests` and the 517 of the probes have the same bytes as before.

Paths into instances and through named blocks
=============================================
"Any named object can be referenced uniquely in its full form by concatenating the names of the module instance or named blocks that contain it. The period character (.) is used to separate names in the hierarchy." "The complete path name to any object starts at a top-level module. This path name can be used from any level in the description. The first name in a path name can also be the top of a hierarchy which starts at the level where the path is being used." (Verilog-AMS 2023, 6.7) "Potential and flow access for named and unnamed branches (including port branches) can be done hierarchically." "Access of parameters can be done hierarchically. However, parameter declaration statements shall not make out-of-module references (e.g., for setting default values)." "Analog user-defined functions can be accessed hierarchically." "It shall be an error to access analog variables hierarchically." "Potential and flow contributions to named and unnamed branches can be done hierarchically." "It shall be an error to assign to an analog variable using hierarchical notation." (6.7.1)

A module reads and drives what its instances have, by the name of the instance and a period:

```verilog
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    leaf #(.g(2.0)) x1(a, b);
    branch (x1.mid, c) hb;
    analog begin
        I(a, c) <+ x1.g * V(x1.mid, b) + x1.f(V(x1.br)) + I(x1.vb);
        I(hb) <+ x1.blk.k * V(x1.p, x1.w[1]);
        I(x1.mid, c) <+ 2.0 * V(x1.mid, c);
    end
endmodule
```

| path | what it is |
|---|---|
| `x1.mid`, `x1.w[1]` | a net of the instance, a bit of a bus of it |
| `x1.p`, `x1.d[1]` | the net that the port `p` of the instance is connected to (the net that the compiler made if the port is left open), the net of a bit of a bus port |
| `x1.br` | a named branch of the instance: `V(x1.br)`, `I(x1.br)`, and a contribution to it |
| `x1.br[1]`, `x1.po[1]` | an element of a vector branch of the instance (`V(x1.br[1])`, `I(x1.br[1])`, and a contribution to it), and the flow into one bit of a bus port of the instance by the branch of that port (`I(x1.po[1])`, read only): see [Vector branches](#vector-branches) |
| `x1.g`, `x1.blk.k` | a parameter, a local parameter or an alias parameter of the instance, and one of a named block of it |
| `x1.f(...)` | an analog function of the instance |
| `y1.y.mid` | the same through an instance of an instance, to any depth |
| `x[0].mid`, `x[-1].g`, `z1.y[1].mid` | the same of one element of an array of instances, by its number |
| `top.x1.mid`, `$root.top.x1.mid` | the same with the name of the module in front |

The path can stand wherever the name of such an item can: in an expression, as the destination of a contribution, as a net of a branch declaration, in the argument of an analog operator and of `ddx()`, and in the value that an instantiation assigns to a parameter of another instance. It can be written in front of the instantiation. It is the item of the flattened module (`x1__mid`, see "The names of an instance"), so the module is the one that has the items of its instances itself: that is what the tests compare it with.

Before, every such path was refused at its place: `expected a scope but found instance 'x1'`.

**Paths into the elements of an array of instances.** "hierarchical_identifier ::= [ $root . ] { identifier [ [ constant_expression ] ] . } identifier" (Syntax 6-9), and "Hierarchical names consist of instance names separated by periods, where an instance name can be an array element." (6.7), with the example `adder1[5].sum`. A name of a path with an index in front of the period is the element of an array of instances that has this number:

```verilog
leaf #(.g(2.0)) x[-1:1](a, b);
analog I(a, c) <+ x[-1].g * V(x[0].mid, x[1].w[1]) + top.x[1].f(V(x[0].br));
```

The number is the one that the range of the array gives the element, also one below zero, in a range that rises or falls. It is written as an integer number with a sign or without, with blanks and comments around it, or as a macro that is such a number. The element is an instance like any other: all of the above holds for it, also through an array in an instance and an array of instances with arrays (`z1.y[1].mid`, `z[-1].y[1].mid`), and its items have the names `x_0__mid` and `x_m1__mid` in the flattened module. An index that no period follows selects the bit of a bus, as before (`x[0].w[1]`).

Before, the period behind the index was a syntax error (`unexpected token '.'; expected ','`). The function that reads a path in the parser of upstream's branch `mb-experimental` is the one that was here (read, not built).

**What is refused**, each at its place in the file as it was written:

- A variable of an instance, read or assigned (`x1.v`, `x1.blk.loc`): `variable 'v' cannot be reached through the instance 'x1'`. So is a genvar of an instance, and a named event has no hierarchical name in this compiler (`-> x1.ev;`, `@(x1.ev)`).
- A path into an instance in the declaration of a parameter (`parameter real q = x1.g;`, also of a local parameter): `the declaration of a parameter refers into the instance 'x1'`.
- A path in the value that an instantiation assigns to a parameter which leads into an instance that is written behind that instantiation, or into its own instance: `the value of the parameter 'g' refers into the instance 'x1', which is written behind this instantiation`. The value is the default of the parameter where the instance is flattened, and "parameters may only refer to parameters (textually) defined before them" is the rule of this compiler for every parameter.
- `$param_given(x1.g)` and `$port_connected(x1.p)`: "$param_given ( module_parameter_identifier )", "$port_connected ( port_scalar_expression )" (Syntax 9-14), and "The behavioral code of a module can depend on the way in which it was instantiated." (9.19) The functions say how the module of the statement was instantiated, and not how it instantiates.
- A path as a port connection (`leaf x2(x1.mid, c);`): a port is connected to a net of the module that has the instance, as before.
- An index of an instance that is not written as an integer number (`x[i].mid` with a variable, a parameter or a genvar, `x[1 - 1].mid`, `x[(1)].mid`): `the index of an instance in a path must be an integer number`. The element of an array is an instance with items of its own, and the nodes of a module are fixed when it is compiled; the range of an array of instances is written with integer numbers as well.
- An index that the array has no element for: `'x[2]' is no element of the array of instances 'x', whose elements are 'x[0]' to 'x[1]'`. The array without an index (`x.mid`): `'x' is an array of instances: a path names one of them ('x[0]')`. An index at what is no array of instances (`x1[0].mid`, `x1.blk[0].k`, `top[0].x1.mid`): `'x1[0]' was not found in the current scope`. `$root` has no index.
- A path into a module of the file that the module has no instance of (`other.q`, `other.h`, `other.f(x)`, `$root.other.q`): `path into the module 'other': the paths of a module lead into itself and into its instances`. A compiled module is the top of what it has, and another module of the file is no part of it. **Before, such a path was compiled:** the net read 0 V, and a parameter ended the compiler (`called Option::unwrap() on a None value` in `osdi/src/eval.rs`). The release v24.0.2mob does the same, and calls a function of the other module.

**Paths through named blocks.** `outer.inner.w`, a path of three names or more through named blocks, was read in the wrong block: the last name was looked up in the first block of the path. Where that block has an item of the name, the path was that item (`outer.inner.w` was `outer.w`, `outer.inner.core.k` was `outer.k`), and where it has none the path was refused (`'w' was not found in 'inner'`). A path of three names or more that starts with the name of the module (`deepm.outer.w`) or with `$root` was refused. The release v24.0.2mob has the same: of the 12 files of the probe with such paths it refuses five and reads another value in five. Now the last name is looked up in the block that the path has led to.

**The name of the module in front of a path.** `leaf.g`, `leaf.blk.k` and `leaf.p` in `leaf` are its own items, and stay so where `leaf` is an instance: there the path starts with the name of the module that is being flattened (`top.x1__g`). Before, a module with such a path could not be instantiated (`'x1__g' was not found in 'leaf'`, at a line of the flattened text). The path keeps the name of the module because a block can have an item of the same name as the module: `selfm.g` is the parameter of `selfm` also in a block that declares a variable `g`. A function that names its module (`f = selfm.g * x;`) read the scope of another module where the file has more than one: a file with another module in front of that one ended the compiler, and the release v24.0.2mob ends as well or refuses the path, depending on the file. `$param_given(leaf.g)` and `$port_connected(leaf.n)` in an instance are what the instantiation says, as without the name of the module. `top.w[1]`, a bit of a bus with the name of the module in front, was refused (`invalid bus bit-select`).

**Nothing is said about the flow of a branch of an instance.** `I(x1.br)` got the warning `Current probe always returns zero` in the file as it was written (the messages of that text are shown where it has an error). The contributions to the branch are in the module of the instance, and nothing says in the body that reads its flow that the branch is a probe: the two lints of [a flow probe](#a-flow-probe) leave such a probe alone.

Not done:

- A genvar as the index of an instance in a path (`x[i].mid` in a loop over the elements) is refused, like every index that is not an integer number.
- The flow into a port of an instance by a path, `I(<x1.p>)`, is refused, as the standard has it (see *The flow into a port*).
- The index of a bit of a bus by a path has its value when the module is compiled. For a bus that is declared in the module of the instance it is made of integer literals and integer operators (`x1.w[1]`, `x1.w[1-1]`, `x1.w[2>>1]`: the library of `x1.w[1]`), or it is a genvar in a loop (`x1.w[g]`: the library of the loop written out); a parameter, a local parameter and a variable are refused (`bus bit-select index must be a constant`). For a bus port of the instance it is an integer literal only (`x2.w[0]`): `x2.w[1-1]` and `x2.w[g]` are `path 'x2.w': 'w' is a bus port of an instance, and a path leads to one bit of it that an integer selects ('x2.w[0]')`.
- An upward path, from the module of an instance into the module that has it (`top.h` in `leaf`), is refused as a path into another module: every module of the file is compiled for itself as well, and has no module above it then.
- A named block in a block of the module that has the name of an instance, or of the module: a path that starts with that name is refused where the instances are flattened (`a path of module 'top' starts with 'x1', which is an instance of it and a named block in a block of the module`). The text alone does not say which of the two is meant.
- A hierarchical branch without a name by the syntax `x1.branch(a, b)`, and `defparam`.

Tests: `hier_paths_twins` (28 modules with paths, with `-s` and without, each against the module that is written by hand without instances: the same nodes, and the same residuals and Jacobian at three operating points), `hier_paths_blocks` (12 lists of paths through three named blocks in each other, in a module by itself and from a module into its instance), `hier_paths_refused` (20 lists of items that do not compile, with `-s` and without, none by a crash of the compiler), `hier_paths_generated` (40 files, more with `HIER_PATH_FILES`: up to six modules with instances of each other and statements with paths through up to three instances to a net, a port, a parameter and a function, with the name of the module in front or without, written in front of the instantiations or behind them; every module of a file has the nodes and the currents of its instances and of what its paths read), `hier_paths_long_and_wide` (a path of 13 names, and a module with 150 instances and a path into each), the UI test `hier_path_errors.va` (17 errors, each at its line with its message), and in `hir` `paths_into_instances` and `paths_that_are_refused_where_the_instances_are_flattened` (the text that the compiler makes, and the messages). For the arrays of instances: `hier_paths_arrays` (29 modules with paths into the elements of arrays, against the module that is written by hand), `hier_paths_refused_arrays` (32 lists of items that do not compile), `hier_paths_generated_arrays` (the generated files with one instantiation in two as an array of one to three instances, with a range that rises or falls and starts at -2 to 2), the UI tests `hier_path_array_errors.va` (25 errors) and `hier_path_root_index.va`, and in `hir` `paths_into_the_elements_of_an_array_of_instances`; `hier_paths_long_and_wide_arrays` has a path with seven indices through 128 instances, and an array of 300 elements with the numbers -150 to 149 and a path into each. A run of the generated test with 600 files (`HIER_PATH_FILES=600`): 2424 modules with 2389 instantiations and 4861 statements, 3227 of them with paths, 9122 paths of two to five names, every module as the reference has it. The same run with the arrays: 2441 modules with 2495 instantiations, 1264 of them arrays with 2496 elements, and 4835 statements, 1945 of them with a path through an element; 4281 paths have an index, 1436 an index below zero, and up to three indices are in one path. 18 changes of the new code that each break one rule (the last name looked up in the first block, a variable reached through an instance, a path that stops at the first instance, a port under the name of the instance, and others) are each found by one of these tests, and so are 15 changes of the code for the arrays; a sixteenth was found by none and showed a condition of the parser that no text needs, which is not there any more. In ngspice with KLU, ngspice with Sparse and VACASK: 4062 checks in `local-probes/ngspice-ver_55/hier-paths` (28 files, and 29 with arrays, by the currents of three sources at the operating point and at 1 MHz, with the module and with its twin; 12 files with paths through named blocks; 33 that are refused, each with what is wrong). No library of the models of `integration_tests` and of the other probes has other bytes than before (629 libraries).

The flow into a port
====================
"The port access function accesses the flow into a port of a module. The name of the access function is derived from the flow nature of the discipline of the port. However (<>) is used to delimit the port name, e.g., I(<a>) accesses the current through module port a." "The expression V(<a>) is invalid for ports and nets, where V is a potential access function. The port access function shall not be used on the left side of a contribution operator <+." (Verilog-AMS 2023, 5.4.3) "A port branch is a special type of branch used to access the flow into a port of a module (see 5.4.3). It is a branch between the upper and lower connections of the port." (3.12.1)

```verilog
I(a, b) <+ 0.75 * V(a, b) + 2.0 * I(<a>);    // the flow into a in a contribution
IB = I(<b>);                                  // in a variable (HICUM L2)
if (I(<a>) > imax) $strobe("Warning: diode is melting!");   // the standard's example
branch (<a>) pa;  ...  x = I(pa);             // a port branch that is declared
V(b, c) : I(<a>) == 0.125;                    // in an indirect branch assignment
```

Before, every one of these read 0 A, without a message, with this compiler and with the release v24.0.2mob (the value of the probe was the constant 0 in `osdi/src/eval.rs`): the first line drew 0.75 A at 1 V in ngspice, where the equation has -0.75 A. Two transistor models of `integration_tests` have the currents of their terminals from such probes, and had them at 0 at every operating point: HICUM L2 (`IB`, `IC`, `IS`, and `BETADC` from them) and MEXTRAM 505 (`ic`, `ib`, `ie`, `isx` and `betadc`, in its `opinfo.inc`).

**What it is.** The flow into a port is what the rest of the circuit delivers to that terminal: the flow that leaves the node of the port through the branches of the module, with the charges of the module in it (`ddt`), so in a transient and in a small signal analysis it is not a function of the potentials alone. The module has the resistive part of that and the charge, and the simulator alone has what the charge is in time. So the flow into a port that is read is an unknown of the simulation, `flow(<a>)`, with the equation `flow(<a>) - (the row of the node of a) = 0`: its resistive part and its charge are those of the row of the node, and the simulator solves it with the others in every analysis. A port whose flow is not read costs nothing.

**`$mfactor`.** The flow is that of one of the devices in parallel, as the flow of a branch is: "The value returned by any branch flow probe in the analog block, including those used in indirect assignments, shall be divided by $mfactor" (6.3.6). The rows of the nodes are multiplied with `$mfactor` after the equation has been made of them.

**A net of the module that is one node with the port.** `V(a, n) <+ 0;` (most of the time under a parameter: a series resistance of zero) makes `a` and `n` one node in an instance that has it, and what leaves that node through the module is the sum of the two rows. Which instance has it is known at its set-up only. The equation has the rows of all the nets that such potentials of zero can make one node with the port, in every instance: a net of the module has nothing else connected to it, so where it is a node of its own its row is zero at the solution, and adds nothing. HICUM L2 is such a module (`b`, `bp` and `bi`; `c` and `ci`; `s` and `si`): its three flows are what the sources deliver with its series resistances at zero and with any of them above zero.

**A potential of zero from a port to another port, or to the reference node.** What flows from the port into either is known outside the module only: the two rows are not rows of the module alone. Such a potential of zero at a port whose flow is read, or at a net that can be one node with it, stays a source of 0 V with its flow as an unknown (`flow(a,b)`), and the simulator is not told to make one node of the two. That holds for these potentials of zero only: every other one is a pair of nodes that the simulator collapses, as before. (A potential of zero between two terminals whose flows are not read is such a pair too, as before, and each simulator does with it what it did: see *A net that is tied to the reference node and to another net*.) Where its statement is reached at the set-up of the instance, the two nets are what one node is, whatever flow the module contributes to that branch: see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero).

**Noise.** A noise source between the port, or a net that can be one node with it, and any other net (another port, a net of the module that is a node of its own, the reference node) is a flow that leaves the port: it is a part of the flow into the port. The module has no value for it. The simulator puts it into the two rows of the source, and an equation that is made of the values of the rows is without it. That is of no consequence where the flow into the port is read at the operating point: in a variable, in a condition, in the power of a noise source (``white_noise(2 * `P_Q * abs(I(<a>)), "shot")``). Where the flow into the port is in an equation (in the value of a contribution, in the argument of a `ddt`, in an indirect branch assignment), the noise of the module at its terminals depends on it. For such a port, each net of the port's group that noise sources leave gets an unknown (`implicit_equation_0` and so on), which is what those sources deliver to the net for one of the devices in parallel: the sources have that unknown as their node in the place of the net, the row of the unknown is `-$mfactor` times the unknown, and the unknown is in the row of the net, and with that row in the equation of the flow into the port. The net receives what it received, and without noise the unknown is 0.

Nothing is added for a source between two nets of the group (the thermal noise of a series resistance from `a` to `n`), for the noise of a branch with a potential (`V(a, n) <+ r * I(a, n) + white_noise(...)`), whose flow is an unknown that is in the rows, and for a noise that has an unknown of its own: those are in the flow into the port as they are. Nothing is added for a port whose flow is in no equation either. HICUM L2 and MEXTRAM 505 are such modules, and their descriptors are as they were.

`I(a, c) <+ V(a, c) / 2.0 + white_noise(1e-18, "w"); I(b, c) <+ 2.0 * I(<a>);` in the circuit of the probe has the noise of the module with a source of 0 V in front of the port at its output, 4.44e-10 V/sqrt(Hz) (1.22e-10 with `$mfactor` at 3), in ngspice with KLU, with Sparse and in VACASK. Without the unknown it had 3.33e-10 (2.73e-10).

**What is refused.**

- `I(<a>) <+ ...` and `I(pa) <+ ...` with a port branch `pa`: `the flow into a port is the destination of a contribution`. Either as the destination of an indirect branch assignment (`I(pa) : V(a) == 0;`): `the flow into a port is the destination of an indirect branch assignment`. The second form stopped the compiler before (`entered unreachable code`, `hir/src/lib.rs`).
- `V(<a>)` and `V(pa)`: `access of port-branch potential`, as before.
- `I(<a>, b)`, `I(pa, b)` and `V(br, a)` with a branch `br`: `invalid argument count: expected 1 arguments but found 2`. Before, a compiler that was built for tests stopped (`assertion left != right failed`, `hir_ty/src/inference.rs`), and the release said `type mismatch: expected   but found net reference`, with nothing between the two words.
- `I(<x1.p>)`, the port of an instance: "For a port probe function call, the nature attribute identifier must be the access function name for the flow nature associated with the port, and the port reference many not use hierarchical specifications, i.e., it must be a declared port of the module in which the port access function is used." (5.5.1) Before, it was the flow into the net that the port is connected to where that net is a port, and an error at a line of the flattened text where it is not.
- `ddx(x, I(<a>))`: the second argument of `ddx` is a `branch_probe_function_call` (Syntax 4-3 and A.8.2), which a port probe is not. As before.
- In the module of an instance (see *In an instance* below): the flow into a port that the module declares ground, `module 'leaf' has the flow into 'p' (<p>), which that module declares ground, and module 'top' has an instance of it: such a flow is not supported in an instance`. "Any net of continuous discipline can be declared to be ground. In this case, the node associated with the net shall be the global reference node in the circuit." (1.3.1.1) The reference node keeps no balance of what flows into it: the flow of a branch into such a port is all that the net which it is connected to carries to the reference node, and not what the instance takes there.
- In the module of an instance: the flow into a port whose discipline has no potential, `module 'leaf' has the flow into 'p' (<p>), which is no port of it that is one net with a potential, and module 'top' has an instance of it: such a flow is not supported in an instance`. The branch into the port has a potential of zero, which is written with the access function of the potential.
- A path to a branch that an instance declares for a port which is left open, `I(x1.qb)`: `path 'x1.qb': 'qb' is a branch of the port 'q' of an instance, and that port is left open: no flow enters there, and a path to such a branch is not supported`.

**In an instance.** A module that reads the flow into one of its ports can be the module of an instance. Before, it was refused there (`the flow into a port of an instance is not supported`), and before that it read 0 A.

```verilog
module sense(p, n, o);
    inout p, n, o;
    electrical p, n, o;
    analog begin
        I(p, n) <+ V(p, n) / 1k;
        I(o) <+ 2.0 * I(<p>);          // what this instance takes from the net at p
    end
endmodule

module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    sense x1(a, b, c);
    sense #(.g(3m)) x2(a, b, c);
    analog I(a, b) <+ V(a, b) / 1k;
endmodule
```

The flow into the port `p` of `x1` is what the branches of `x1` take from `a`, and not what `x2` and `top` take there. The instances are flattened into the module, where the branches of all three are at `a`. So a port whose flow the module of the instance reads is a net of the instance, a branch with a potential of zero leads to it from the net that the port is connected to, and the flow into the port is the flow of that branch (see [The flow of a potential of zero](#the-flow-of-a-potential-of-zero)). For `x1` the flattened module has

```verilog
electrical x1__p;
branch (a, x1__p) x1__flow__p;
analog V(x1__flow__p) <+ 0;
```

and `I(x1__flow__p)` where the module has `I(<p>)`. A port that is not read is the net that it is connected to, as before.

- A branch that the module declares for the port (`branch (<p>) pb;`) is that branch: `I(pb)` in the module, and `I(x1.pb)` in the module that has the instance. "Potential and flow access for named and unnamed branches (including port branches) can be done hierarchically." (6.7.1)
- No flow enters at a port that is left open: `I(<q>)` and `I(qb)` are 0 in that instance. The port has the net that the compiler makes for an open port, as before, and no branch.
- `x1.p`, a path to the port in the module that has the instance, is the net that the port is connected to, as it is for every port: `I(x1.p, b) <+ ...;` in `top` is a branch of `top` at `a`. "An access function in a module can have one or more hierarchical net references to nets in other module instances. In these cases, a new unnamed branch is created in the module containing the access function call." (5.5.4) What it carries does not enter the instance at its port.
- The access functions are those of the discipline of the port: `Temp(x1__flow__t) <+ 0;` and `Pwr(x1__flow__t)` for a thermal port.
- Each port that is read has its branch in each instance: in an instance of an instance, in each element of an array of instances, at a net that is declared ground, and where two ports of the instance are at one net (the noise of a source between them flows around through both, and is in the flow into each).
- The branch has the name `flow__` and the name of the port behind the names of the instances, with underscores at its end where the module of the instance or the flattened module has an item of that name.

It costs one node and the unknown of one flow for each port that is read, in each instance: `x1` above adds the node `x1__p` and the unknown `flow(x1__flow__p)`, with `-s` and without. A module that reads no flow into a port is flattened as before.

**A bit of a bus port.** `I(<t[1]>)` is the flow into the bit 1 of the bus port `t`: "port_probe_function_call ::= nature_access_function ( < analog_port_reference > )" with "analog_port_reference ::= port_identifier | port_identifier [ constant_expression ] | hierarchical_port_identifier | hierarchical_port_identifier [ constant_expression ]" (Syntax 5-3). Before, it was a syntax error (`unexpected token '['; expected '>'`), with this compiler and with the release v24.0.2mob.

```verilog
`define W 3
module taps(t, o);
    inout [0:`W-1] t;
    inout o;
    electrical [0:`W-1] t;
    electrical o;
    genvar i;
    analog begin
        for (i = 0; i < `W-1; i = i + 1)
            I(t[i], t[i+1]) <+ V(t[i], t[i+1]) / 1k;
        I(o) <+ 2.0 * I(<t[0]>);               // an integer
        I(o) <+ 3.0 * I(<t[`W-1]>);            // a constant expression
        for (i = 0; i < `W; i = i + 1)
            I(o) <+ (1.0 + i) * I(<t[i]>);     // a genvar of the loop
    end
endmodule
```

- The index is what the index of a bit is elsewhere (`V(t[i+1])`): it is made of integer literals, integer operators and the genvars of the loops around it, and is known when the module is compiled. What is wrong with it is said in the same words: `bus bit-select index out of range`, `bus bit-select index must be a constant` (a variable, a parameter, a real number), `genvar 'i' is read outside a loop on it`, `'t' has 1 range and is used with 2 indices`.
- The bit is a port as any other: what is said above of the flow into a port holds for it, with the unknown `flow(<t[1]>)`. The flow as the destination of a contribution, the potential `V(<t[1]>)` and a second argument are refused in the words that they are refused in for a port.
- The bus without an index, `I(<t>)`, is `'t' requires a bit-select [i]`. Before, it was `'t' was not found in the current scope`.
- A bit of a bus that is no port, `I(<w[1]>)`, is `expected a port reference but no direction was declared for net 'w[1]'`; an element of an array variable, `I(<z[1]>)`, is `expected node but found variable 'z'`; a port that is no bus with an index, `I(<b[0]>)`, is `invalid bus bit-select`.
- A branch is declared for a port: "port_branch_declaration ::= branch ( < port_identifier > ) list_of_branch_identifiers ;" (Syntax 3-9). `branch (<t[1]>) pt;` is `a port branch is declared for a port, and 't[1]' is a bit of one`. For a bus port, "A port branch is a vector branch if the port identifier is a vector port." (3.12.1): `branch (<t>) pt;` declares one port branch for each bit of the port, and `I(pt[1])` is the flow into the bit `t[1]`, as `I(<t[1]>)` is (see *The branch of a bus port* in [Vector branches](#vector-branches)). Before, it was `bus 't' requires a bit-select [i]` and `'t' was not found in the current scope`, and `branch (<t[1]>) pt;`, which the first of the two asks for, was a syntax error.

In an instance, the bus port of a module that reads the flow into one of its bits is a bus of the instance, and each bit that is read is behind a branch with a potential of zero, as a port that is read is. For `taps x1({a, b, c}, o);`, if `taps` had `I(<t[0]>)` alone:

```verilog
electrical [0:2] x1__t;
branch (a, x1__t[0]) x1__flow__t__0;
analog V(x1__flow__t__0) <+ 0;
analog V(x1__t[1], b) <+ 0;
analog V(x1__t[2], c) <+ 0;
```

and `I(x1__flow__t__0)` where the module has `I(<t[0]>)`. A bit that is not read is tied to its net as before, and is one node with it. The name of the branch is `flow__`, the name of the bus, `__` and the index (`flow__t__m1` for the bit -1), behind the names of the instances.

- An index that is no integer literal has its value where the body is lowered, which is after the instances are flattened. Every bit of the port is behind a branch then, and the flow is written for each value of the index: `I(<t[i]>)` is `((x1__i) == 0 ? I(x1__flow__t__0) : ((x1__i) == 1 ? I(x1__flow__t__1) : ((x1__i) == 2 ? I(x1__flow__t__2) : 0.0)))`. The index is a constant where that is lowered, so one of the flows is left. A branch whose flow is left nowhere makes one node of its two nets: a module that reads one bit of three with `I(<d[3 - 1]>)` has the unknowns of the module that reads it with `I(<d[2]>)`.
- An index that selects no bit of the bus is an error of the module on its own, at its place in the source, and the module with the instance adds none: a file with an error is not flattened.
- No flow enters at a bit that nothing is connected to (a bus port that is left open): `I(<t[0]>)` is 0 in that instance.
- A path into the instance to a bit that is read (`x1.t[0]`) is the net that the bit is connected to, as a path to a port that is read is (5.5.4).
- A bus port that the module declares ground and one whose discipline has no potential are refused as such a port is, and `I(<x1.t[0]>)` stays refused (5.5.1).
- A branch that the module declares for the bus port (`branch (<t>) pt;`) has its elements at these bits: `I(pt[k])` in the module is what `I(<t[i]>)` is for the bit of that element, and `I(x1.pt[k])` in the module that has the instance is the same flow, also for an element that the module of the instance does not read (see *The branch of a bus port in an instance* and *An element of the branch of a bus port by a path* in [Vector branches](#vector-branches)).

It costs one node and the unknown of one flow for each bit that is read, in each instance.

**What it costs.** One unknown for each port whose flow is read, with a row of the matrix that has the entries of the rows it is made of. HICUM L2 reads three: its descriptor has 20 nodes for 17 and 126 entries of the matrix for 94, an instance in ngspice has 8 unknowns of its own where it had 5 (13 for 10 with its series resistances), its library has 231648 bytes for 227464, and a transient analysis of 200000 steps in ngspice takes 1.20 s for 1.08 s (1.41 s for 1.25 s with the series resistances; the best of five runs each, on a machine that was doing other work), with the same count of iterations and the same currents. MEXTRAM 505 reads four: 18 nodes for 14, and 147 entries for 110. The pairs of nodes that the simulator collapses are the same in both. A module that has the flow into a port in an equation has one more unknown for each net of that port's group that noise sources leave (see *Noise* above); a module without such a source is as it was.

Tests: `port_flow_into_a_port` (23 modules, each with `-s` and without, with one device and with three in parallel, with its series resistances at zero and above: each is solved in a circuit that the test has, a source behind a conductance at each terminal, with the residuals and the matrix of the module; the unknowns of the instance by name, and the unknown of each flow and the variable that is assigned it against what flows through that conductance, at the operating point and for small signals at 1 mrad/s, 1 rad/s and 1 krad/s with the stimulus at each terminal in turn), `networks_port_flows` (240 generated networks with flows that depend on the flow into a terminal and variables with it, with `-s` and without, with the parameter of the statements on and off: every residual and every entry of the matrix; `NETWORK_SEEDS` takes more), the UI test `port_flow_errors` (9 errors, each at its line), and for instances `port_flow_instances` (28 modules with instances, 11 of them with a bus port, each against a twin that is written without instances and has a source of 0 V in front of each port that is read, with `-s` and without, with one device and with three in parallel: the potentials of the terminals at the operating point, the density of the noise at each terminal at three frequencies, and the unknowns of the instance by name) and `the_flow_into_a_port_of_an_instance` in `hir` (the flattened text of each form above, and the refusals; 17 mutations of the new lines of the compiler each make it fail). In the simulators: `local-probes/ngspice-ver_55/port-flow/run.py` (26 modules, each with a twin that has a source of 0 V in front of each port, among them the standard's noise model of a diode; ngspice with KLU and with Sparse, and VACASK; the operating point, three frequencies, every point of a transient analysis, and the noise; HICUM L2 and MEXTRAM 505 with four sets of parameters each in ngspice; with `-s` and without: 14184 checks, and 36 notes for the noise, which was not in the flow then. With the release v24.0.2mob the same probe has 2630 failures of 5250 checks without `-s`). Of the 629 recorded libraries, the 4 of HICUM L2 and MEXTRAM have other bytes. For instances: `local-probes/ngspice-ver_55/port-flow-instances/run.py` (14 modules with instances at the operating point, with the source at 1 mV and at 3 V and with 1, 3 and 250 devices in parallel, and one with a capacitance in a transient analysis, with a ramp of 1 V in 1 ms and in 1 us and with 1 and 3 devices in parallel: the current into two terminals against the value by hand; ngspice with KLU and with Sparse, and VACASK; with `-s` and without: 1088 checks. The release v24.0.2mob has no instances, and a syntax error for each of the files). The 112 libraries of the models of `integration_tests` and the 517 of the probes have the same bytes as before. For a bit of a bus port: `port_flow_bus_ports` (27 modules with a bus port: the 22 cases of `port_flow_into_a_port` that declare no branch for a port, written with the bits of one bus port in the place of the three terminals, and 5 for the index and the range of the bus; each in the circuit of that test with its checks, and against the module with the three terminals: the unknowns by name, their values at the operating point, every entry of the matrix there and the variables; with `-s` and without, with one device and with three in parallel), `the_flow_into_a_bit_of_a_bus_port_of_an_instance` in `hir` (the flattened text and the refusals), the UI tests `port_flow_bus_errors` (each error at its line) and `port_flow_bus_instance_errors` (2), and the body of `branch_access.va` in `hir_def`; 31 mutations of the new lines each make one of these fail. In the simulators: `local-probes/ngspice-ver_55/port-flow-bus/run.py` (20 modules at the operating point, 7 that have the bus port themselves and 13 with instances of modules that have one, and 2 with a capacitance in a transient analysis; ngspice with KLU and with Sparse, and VACASK; with `-s` and without: 1582 checks. The release v24.0.2mob has the syntax error for each of the 22 files). The 112 libraries of the models of `integration_tests` and the 517 of the probes have the same bytes as before.

Tests of the noise: `port_flow_noise` (19 modules, each against a module with a source of 0 V in front of each port, in the same circuit: the density of the noise at every terminal at three frequencies, in all and for the sources of each name, for a unit of each source the flow into a port against what the conductance in front of that terminal delivers, and which modules have the unknown of the noise and which have none; with one device and with three in parallel, with `-s` and without) and `port_flow_noise_generated` (6 seeds of 40 generated modules, with `-s` and without, with 1, 3 and 250 devices in parallel: ties, named branches, three to five branches with resistances from 0.5 to 200, white and flicker noise with powers from 1e-22 to 1e-14, a diode with shot noise from the flow into a port, flows that depend on the flow into a port with factors from 0.01 to 30; `NETWORK_SEEDS` takes more: 60 seeds are 2400 modules and 35584 comparisons, with no difference). The probe has 32 modules now, the two of the 36 notes among them as checks: 16840 checks. For the libraries that changed see [The noise of a branch whose flow is an unknown](#the-noise-of-a-branch-whose-flow-is-an-unknown).

A flow on the branch of a potential of zero
===========================================

```verilog
if (rd > 0.0) I(d, di) <+ V(d, di) / rd;
else V(d, di) <+ 0.0;
I(d, di) <+ white_noise(4.0 * `P_K * $temperature * gd, "rd");   // without a condition
```

With `rd` at zero the last statement contributes a flow to a branch that has a potential. The standard: "contributing a flow to a branch which already has a value retained for the potential results in the potential being discarded and the branch being converted to a flow source" (Verilog-AMS 2023, 5.6.1.3). By that the branch is the flow of the noise alone, and `d` and `di` have no connection.

A potential of zero is a pair of nodes that the simulator collapses as well (see [A net that is tied to the reference node and to another net](#a-net-that-is-tied-to-the-reference-node-and-to-another-net)), and where the simulator makes one node of the two nets, a flow between them is nothing, in whatever order the statements are. That is what this compiler does, and the release v24.0.2mob, and models are written for it: the BSIM4 of `integration_tests` has the noise of its drain and source resistances without a condition behind `V(d, di) <+ 0.0;`. Measured with 1 mS from `di` to the reference node and 1 V at `d`: the module above draws 1 mA with `rd` at zero, and so does `V(d, di) <+ 0.0; I(d, di) <+ V(d, di) / 1k;`, where the standard has 0 A and 0.5 mA.

The simulator makes the one node where the statement of the potential of zero is reached at the set-up of the instance: under no condition, or under one of parameters. Three things follow, and a fourth is in the next section: the flow of such a branch, where the module reads it.

**A potential of zero that stays a branch.** Where the module reads the flow into a port, a potential of zero from that port (or from a net that can be one node with it) to another port or to the reference node is no pair for the simulator: it stays a source of 0 V (see [The flow into a port](#the-flow-into-a-port)). It is what the one node would have been: a source of 0 V wherever its statement is reached, with a flow that is contributed to the branch in front of it or behind it being nothing. From the commit of the flow into a port (`cd4d111d`) to this one it was not: the flow behind the potential of zero discarded it, and the two nets had no connection. `ia = I(<a>); I(b, c) <+ V(b, c) / 1k; if (rdsmod != 0) I(a, b) <+ V(a, b) * 10; else V(a, b) <+ 0.0; I(a, b) <+ white_noise(4 * `P_K * $temperature * 10, "Rd");` with `rdsmod` at 0, 1 V at `a` and `c` at the reference node drew 0 A in ngspice, with `-s` and without; it draws 1 mA, as it does without `ia = I(<a>);`, and as it does with the release v24.0.2mob, where the two ports are a pair for the simulator. With a potential that is not zero contributed behind the potential of zero (`V(a, b) <+ 0.0; V(a, b) <+ 0.125;`), the branch is that potential, with the flow into a port read or not: a branch that is a source of potential at the end is that source. With a flow behind both (`V(a, b) <+ 0.0; V(a, b) <+ 0.125; I(a, b) <+ V(a, b) / 1k;`), the flow discards the potential that is not zero, the statement of the potential of zero was reached at the set-up, and the two nets are one node, with the flow into a port read or not: with `I(b, c) <+ V(b, c) / 1k;`, 1 V at `a` and `c` at the reference node the module draws 1 mA, with `ia = I(<a>);` and without it, with `-s` and without, as it does with the release v24.0.2mob; the standard has 0.5 mA.

**A potential of zero that is not known at the set-up.** Its statement is under a condition that depends on the solution, or on a variable that is kept from one evaluation to the next: what the statement of an event assigns with `-s` (a variable of `@(initial_step)` too, unless the set-up knows its value: see [A statement of `@(initial_step)` that computes from the parameters](#a-statement-of-initial_step-that-computes-from-the-parameters)). The collapse hint of such a statement is no part of the set-up, and no simulator makes one node of the two nets. The branch is a branch of the module there, and what the one node would have been: a source of 0 V while the potential of zero holds, with a flow that is contributed to the branch behind it being nothing, but a flow of zero. BSIM4 has its choices from `@(initial_step)` (`rdsmod` and the others, in a block of some 6800 lines), so with `-s` its `V(d, di) <+ 0.0;` was no pair for the simulator when this was written. Until this change the noise behind it discarded it, as the standard has it, and the model drew no current at all with `-s`: 0 A where 0.146 mA flow without `-s`. It draws the same 0.146 mA now. An instance had 21 unknowns in ngspice with `-s` then, where it had had 19 (the flows of its two series resistances had become unknowns), and 2 without `-s`: with `-s` its potentials of zero were not known at the set-up, and its seven inner nets were nodes whatever its parameters are. Since then the choices of such a statement are values of the set-up with `-s` as well, and an instance has the unknowns that it has without `-s`.

For a condition that depends on the solution this is not what the standard has, and not what the release v24.0.2mob does. `if (V(c) > 0.5) I(a, n) <+ V(a, n) / 4.5k; else V(a, n) <+ 0.0; I(a, n) <+ V(a, n) / 4.5k + white_noise(1e-20, "w");` with 1 kOhm from `n` to `b`, 1 kOhm from `b` to the reference node, 1 V at `a` and `c` at 0 V draws 0.5 mA: the switch is closed. The release v24.0.2mob draws 0.1538 mA there, as this compiler did: the flow behind the potential of zero is all there is on the branch. With a parameter in place of `V(c) > 0.5` both draw the 0.5 mA. By the letter of the standard a potential of zero with a flow behind it is a statement without an effect wherever both are reached; here it is the same device whether its condition is a parameter, a variable that is kept, or the solution.

**A flow of zero behind a potential of zero.** `V(d, di) <+ 0.0; if (open) I(d, di) <+ 0.0;` is a switch that is closed unless `open` holds, by the standard: a flow of zero is its statement of an open switch (`if (closed) V(p, n) <+ 0; else I(p, n) <+ 0;`, the example of 5.6.1.3). It is the one flow that is not nothing behind a potential of zero: it takes the collapse hint back, and a potential of zero behind it gives the hint again. The hint of such a branch is not where the statement of its potential of zero is but at the end of the analog block, under the condition that the last of these statements that was reached is a potential of zero. Where that is known at the set-up of the instance, the simulator makes the one node or does not. Where it depends on the solution, the hint is no part of the set-up, no simulator makes one node of the two nets, and the branch is a branch of the module: a source of 0 V while it is closed, whatever other flow is contributed to it (as on the one node), and what the flows behind the flow of zero make it while it is open. Until this change the switch did not open: the statement of the potential of zero is reached at every set-up, and the simulator made the one node. With 1 kOhm behind the switch, in ngspice: with `open` a parameter that is 1 the module drew 1 mA at 1 V, and draws 0 A; with `open` as `V(d, s) > 2.0` it drew 3 mA at 3 V, and draws 0 A there and 1 mA at 1 V, with `-s` and without. The release v24.0.2mob has the 1 mA and the 3 mA.

A flow that is not zero does not open the branch, under a condition of parameters or under one that depends on the solution: `V(d, di) <+ 0.0; if (V(d, s) > 2.0) I(d, di) <+ V(d, di) * 1e-6;` draws 3 mA at 3 V, with this compiler and with the release v24.0.2mob, where the standard has 2.997 uA. Models are written for that as well: the MVSG_CMC of `integration_tests` has `if (rcd_w <= minr) V(d, drc) <+ 0; else I(d, drc) <+ V(d, drc) / rdi;` and further down `if (rdi > minr) I(d, drc) <+ white_noise(4.0 * `P_KK * tdut / rdi, "rcd");`, where `rdi` depends on the temperature of the device, which is the potential of a node of the module (`Temp(dt)`). A switch with a resistance while it is open is written with `else`, as the standard's example is: `if (V(d, s) > 2.0) I(d, di) <+ V(d, di) * 1e-6; else V(d, di) <+ 0.0;` draws 2.997 uA at 3 V.

Tests: `port_flow_ties` (11 modules that read the flow into a port and have a potential of zero that stays a branch, with a flow on that branch: noise behind it, noise in the other direction in front of it and behind it, a capacitance, a conductance, at another port and at the reference node, on a branch that is declared, on a net that can be one node with the port, with a potential in the other arm and the flow under a condition of its own, with a potential that is not zero between the potential of zero and the flow, under a condition that depends on the solution; each against a module with a source of 0 V in front of each port whose flow is read, where the potential of zero is between nets that the simulator makes one node; the potentials of the terminals, and the density of the noise at each terminal at three frequencies, with one device and with three, with `-s` and without; and 2 modules with a potential that is not zero behind the potential of zero, each against the module without that statement. Before, 1016 differences in 9 of the 11) and `port_flow_ties_generated` (6 seeds of 40 generated modules with flows on the branches of their series resistances, by chance noise in either direction, a capacitance or a conductance, in front of the statement of the resistance and behind it, and by chance a potential that is not zero in front of those behind it; before, 13968 differences in 3578 comparisons; with `NETWORK_SEEDS=60`, 2400 modules: 35718 comparisons, with no difference). Eight changes of the new lines made by hand each fail these tests. In the simulators: 5 more modules in `local-probes/ngspice-ver_55/port-flow/run.py` (37 modules and 20802 checks now, in ngspice with KLU and with Sparse and in VACASK, with `-s` and without; with the new lines switched off, 1296 of them fail, all in these 5 modules). Of the 629 recorded libraries, none has other bytes: HICUM L2 and MEXTRAM 505, which read the flow into their ports, among them.

Tests of the flow of zero: `switch_opens` (15 modules, each against the module that says the same with `if` and `else`, in the circuit of the tests of the flow into a port: under a parameter and under a condition that depends on the solution; from a port to a net of the module, between two such nets, from one to the reference node, on a branch that is declared; a potential of zero behind the flow of zero, without a condition and under one; noise and a conductance behind the flow of zero; with the flow into the port read, where the potential of zero stays a branch; and three with a flow that is not zero, which stay one node. The potentials of the terminals and the density of the noise at each terminal at three frequencies, with one device and with three, with `-s` and without. Before, 1032 differences in 11 of the 15: the 4 others are what was so before). `port_flow_ties_generated` has by chance a flow of zero under the parameter of the other resistance behind the statements of a series resistance, and flows behind that: 6 seeds are 3616 comparisons, and with `NETWORK_SEEDS=60` 36322, with no difference (104 times a generated circuit has no operating point and is not compared: the solver of the test takes a potential above 1e9 V for the answer of a matrix that has no inverse but for rounding, which one circuit of seed 5008 has; ngspice with Sparse reports a singular matrix for it). Seven changes of the new lines made by hand each fail `switch_opens`. In the simulators: `local-probes/ngspice-ver_55/switch-open/run.py` (15 modules and 1472 checks, in ngspice with KLU and with Sparse and in VACASK, with `-s` and without; with the line taken out that lets a flow of zero change what the branch is, 496 of them fail, in 11 of the 15 modules). Of the 629 recorded libraries, none has other bytes.

Tests of the potential of zero that is not known at the set-up: `switch_later` (11 modules, each against the module that says the same with `if`, `else` and a parameter, as `switch_opens` has it: under a variable of an `@(initial_step)` that stands under `if (1)`, so that it runs at its event only and its variable is kept (the test checks that the module has no pair of nodes for the set-up where its twin has one), with noise behind the potential of zero in either direction, with a conductance and a capacitance behind it, without `else`, between two nets of the module, from one to the reference node, on a branch that is declared, and with a flow of zero behind it under a second such variable; under a condition that depends on the solution; and two with the flow into the port read. With `-s` and without; the simulator of these tests has the flag of the initial step in every evaluation, each being the first of its instance. Before, 690 differences in 10 of the 11: the other is the one with the flow of zero). `port_flow_ties_generated` has by chance a variable of `@(initial_step)` (under `if (1)` as well) as the condition of a series resistance, where its twin has the parameter: before, 10228 differences in the 3616 comparisons of 6 seeds; with `NETWORK_SEEDS=60` 36322 comparisons, with no difference (655 of the 2400 modules have such a variable). One module of `port_flow_ties` has the flow of its branch as an unknown where it had one for the noise of that flow. Five changes of the new lines made by hand each fail these tests. The snapshots of `diode` and `op_dependent_collapse_hint` in `sim_back` have other numbers for their values and nothing else. In the simulators: `local-probes/ngspice-ver_55/switch-later/run.py` (16 modules: the switches above, between two terminals, and in chains of two links to the reference node and between two terminals with one link under a variable of `@(initial_step)` and the other under a parameter; and a switch that `@(cross)` opens and closes in a transient analysis, with noise and a capacitance behind its potential of zero; 1611 checks in ngspice with KLU and with Sparse and in VACASK, with `-s` and without; with the compiler of the commit before, 420 of them fail: 3 modules without `-s`, 14 with it, and the transient analysis) and `local-probes/ngspice-ver_55/compact-full/run.py` (31 modules of the 25 model directories of `integration_tests` with 84 sets of model parameters, each compiled with `-s` and without and put into one circuit: the currents at the operating point, the gain and the noise at two frequencies are the same with either library; 164 circuits and 554 checks, in ngspice with KLU and with Sparse; BSIM4 with its body network, `rbodymod=1` and `2`, is solved with neither library, as before; with the compiler of the commit before, 48 of the 62 checks of BSIM4 fail). Of the 629 recorded libraries one has other bytes: BSIM4 with `-s`.

The flow of a potential of zero
===============================

```verilog
V(a, n) <+ 0;
I(c) <+ 2.0 * I(a, n);
```

"Both the potential and the flow of a source branch are accessible in expressions anywhere in the module." (Verilog-AMS 2023, 5.4.2.2) A potential of zero is a source of potential, and its flow is what the rest of the circuit sends through it: the two statements above are the ammeter of the language, the input of a source that a current controls.

Where the simulator makes one node of the two nets, there is no branch that the flow could be an unknown of: the unknown of the flow was taken away with the one node, and the flow read 0 A. Measured in ngspice with 1 kOhm from `n` to the reference node and 1 V at `a`: 1 mA flows through the branch, and the module sent 0 A into `c` where 2 mA are expected. That was so with `-s` and without, on a branch that is declared, and with `if (r > 0.0) V(a, n) <+ r * I(a, n); else V(a, n) <+ 0;` at `r` of zero, and it is so with the release v24.0.2mob. Between two terminals the same module sent the 2 mA in ngspice, which makes no node of two terminals, and 0 A in VACASK, which does.

**An instance that reads the flow keeps the branch.** The collapse hint of a potential of zero whose own flow is read somewhere in the module is not where its statement is but at the end of the analog block, under the condition that no probe of that flow was reached. An instance whose statements reach a probe has no hint: the branch is a source of 0 V with its flow as an unknown, and the two nets are two nodes. An instance that reaches none has the one node, as before:

```verilog
if (r > 0.0) V(a, n) <+ r * I(a, n);
else V(a, n) <+ 0;
```

reads the flow where it has the resistance, and is one node where it has none. A probe under a condition that depends on the solution is not known at the set-up: the hint is no part of the set-up then, and the branch stays in every instance. A probe is one whether its value is used or not (`x = I(a, n);` with `x` read nowhere keeps the branch as well: the hint is decided before the compiler knows what is used).

Only the flow of the branch itself is that. The unnamed branch between two nets and a branch that is declared between them are two branches (3.12), and a probe of the one does not keep the potential of zero of the other.

A flow that is contributed to the branch behind the potential of zero is nothing there, as everywhere (see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero)): the branch that stays is what the one node would have been, a source of 0 V, and its flow is what the rest of the circuit sends through it. A flow of zero opens it, and the flow of the open branch is zero.

**The flow of a branch beside a potential of zero.**

```verilog
branch (a, n) br;
...
V(br) <+ 0;
I(a, n) <+ V(a, n) / r + is;
x = I(a, n);
```

The unnamed branch is a source of flow, and its flow is what is contributed to it: `is`, with the potential of zero of the other branch across it. The unknown of that flow was taken away with the one node as well, in every instance, and `x` was 0. It is taken away now in the instances that reach no probe of it, and stays an unknown in those that reach one (and in every instance where that is not known at the set-up): its equation holds with the one node as it does without. The flag for that is one of the set-up, as the flag that takes the unknown of an implicit equation away is.

The correlated noise of the BSIM4 of VACASK (`devices/spice/bsim4v8.va`) is written that way: three branches from the net `noise_int` to the reference node, the flows of two of them read where `tnoimod` is 2, and `V(noise_int) <+ 0;` elsewhere. Its instances have the unknowns that they had: none of the network without `tnoimod=2`. (The first form of this change kept such a flow in every instance, and the recorded descriptor of that model showed it: two pairs less.) Measured in ngspice with the library of this compiler and that of the release v24.0.2mob, an n-channel device of 1 um by 100 nm with 1 kOhm at its drain: the same potential at the drain (0.8735052 V), the same noise there (2.942920e-04 V in all from 1 kHz to 1 MHz with `tnoimod` at 0, 2.942854e-04 V with it at 2), and the same unknowns of the instance, none of the network with `tnoimod` at 0 and its three with it at 2.

**Between two terminals** (or a terminal and the reference node) the flow of a source of flow has no pair, and is an unknown in every instance. A simulator that makes no node of two terminals has a branch of its own for a potential of zero between them, or the module's: the ngspice of this work takes a node of the module that is the flow of a branch between the two terminals, and that the module says is the reference node while the pair is on, for the flow of that potential of zero, with the module's equation as the branch (`tie_of_flow()` in `osdisetup.c`; the descriptor does not say which branch a flow belongs to). The equation of a source of flow is no potential of zero. `branch (a, b) pb; ... V(pb) <+ 0; I(a, b) <+ V(a, b) / 9k + 1m; if (sense) I(c) <+ 2.0 * I(a, b);` with 3 V at `a` and 1 kOhm from `b` to the reference node drew 1.2 mA there where 3 mA flow: with the release v24.0.2mob with `sense` at 0 and at 1, and with this compiler with `sense` at 0 before it left that pair out. VACASK, which makes one node of two terminals, drew the 3 mA.

**A source of potential beside a potential of zero.**

```verilog
branch (a, n) br;
...
V(a, n) <+ 0;                 // the unnamed branch: a and n are one node
V(br) <+ 2k * I(br) + 2m;     // 0 = 2k * I(br) + 2m
I(c) <+ 3 * I(br);
```

The branch that is declared is a source of potential, and its equation holds with the one node as it does without: with a potential of zero across the branch, the flow is what the equation gives, `-e / r` for `V(br) <+ r * I(br) + e;`. Here that is -1 uA, and -3 uA at `c`. "The assignment to V(res) makes res a potential source branch and I(res) simply accesses the optional flow probe built into the potential source branch." (Verilog-AMS 2023, 5.6.3) The unknown of that flow was taken away with the one node, in every instance in which the two nets were one node and whichever branch the potential of zero belongs to: the pair of a flow was found by the two nets of its branch alone. `I(br)` read 0, the equation of the branch was dropped, and nothing flowed at `c`, without a message. The standard sets the flow of a branch to zero in two sentences, "The branch flow of a potential probe is zero (0)." (5.4.2.1) and "If a value is not assigned to a branch, and it is not a probe branch, the branch flow is set to zero (0)." (5.4.4), and this branch is neither: it is assigned.

The unknown of such a flow stays now in every instance, and the descriptor has no pair for it. That holds beside the unnamed branch in either direction (`V(n, a) <+ 0;`), beside another branch that is declared, in either direction, for a branch that is declared in the other direction itself, from a net to the reference node, beside a flow probe (which has a potential of zero, see [A flow probe](#a-flow-probe)) and beside a potential of zero under a parameter, in the instances in which it holds (in the others the branch has what is across it, as before). The flow is the same whether the potential of zero is written in front of the branch or behind it. It was held for 2 kOhm and 2 mV (-1 uA), 1 mOhm and -3 V (3 kA), 1 GOhm and 5 uV (-5 fA), 2 Ohm and -0.5 V (0.25 A) and a resistance alone (no flow, with the unknown), and with a time derivative, a noise source and another potential in the equation of the branch. A branch that is a source of potential in one instance and a source of flow in another (`if (p) V(br) <+ r * I(br) + e; else I(br) <+ g * V(br) + is;`) is the same: its unknown stays, and its flow is `-e / r` or `is`, where it read 0 in both.

As before: the flow of a branch whose own potential of zero makes the one node goes with it (`if (r > 0) V(br) <+ r * I(br); else V(br) <+ 0;` has the pair of its flow, which the set-up marks with the pair of the two nets), a source of flow beside a potential of zero (above), a source of potential with no potential of zero between its nets, and one from a net to itself (`branch (a, a) br;`), whose flow is the unknown of the same equation.

Between two terminals (`a` and `n` both ports) the descriptor has the pair of the two terminals and none for the flow of `br`, where it had one that the set-up marked. The tests of the compiler make no node of two terminals: between two ports they hold the pairs of the descriptor, the marks of the set-up and the row of the flow of the branch (`tie_flow_beside_pairs`, `tie_flow_later`, `tie_flow_later_source`), and no solved value. The simulators were run with such modules in the review of this change: ngspice (the fork at its build `eb6233224`, with KLU and with Sparse) and VACASK, with `-s` and without, with the branch between two terminals, between a terminal and a net of the module and from a terminal to the reference node. The operating point with `r` from 1 mOhm to 1 GOhm and `e` from 7 nV to 1 kV in both signs and at 0, four DC sweeps of a potential in the equation of the branch (over 5 uV, 2 mV, 3 V and 300 V to either side), AC at 1 Hz, 1 kHz and 1 MHz and a transient analysis: every value as by hand, also with three devices in parallel, and with `ls * ddt(I(br))` in the equation of the branch in AC.

**Two branches that can each be the potential of zero.**

```verilog
branch (a, n) b1, b2;
...
if (p1) V(b1) <+ 0; else V(b1) <+ r1 * I(b1) + e1;
if (p2) V(b2) <+ 0; else V(b2) <+ r2 * I(b2) + e2;
```

With `p1` at 1 and `p2` at 0 the two nets are one node by the first branch, and the second one is a source of potential beside it: `I(b2)` is `-e2 / r2`, where it read 0. With `p1` at 0 and `p2` at 1 it is the other way round. With both at 1 the two flows go with the one node, and with both at 0 the nets are two nodes and each branch has what is across it: these two are as before. The descriptor has the pair of each flow, as before. What is new is in which instances the set-up marks it: the pair of a flow is marked where the pair of the two nets is marked and that branch itself is the potential of zero. That is a flag of the set-up, as the one above is, for a branch that is a source of potential somewhere in the module, or whose flow is read, and that has a potential of zero of its own, where another branch between the same two nets has one too. A branch whose flow is read has the flag as a source of flow and with no other contribution at all: with `if (p2) V(b2) <+ 0; else I(c) <+ 5 * I(b2);` as the second line, `p1` at 1 and `p2` at 0, the flow of `b2` is an unknown, where it was none, and it is 0 A as it was. A module without such a branch has no such flag.
- Where the potential of zero of such a branch is not known at the set-up (it is under a condition that depends on the solution, `if (V(c) > 0.5) V(b2) <+ 0; else V(b2) <+ r2 * I(b2) + e2;`), the set-up marks the pair of its flow in no instance, and the unknown stays in every instance: the flow is `-e2 / r2` where the branch is the source of potential beside the potential of zero of the other one. Where both are a potential of zero, the two nets are one node by the other branch, and the flow of this one is zero: in such an evaluation the equation of its unknown is the flow itself, `I(b2) = 0`, where the potential across the branch says `0 = 0` on the one node and does not tell the flow. The evaluation knows the one node by what the last set-up of the instance has marked for the pair of the two nets. A set-up of the instance can follow an earlier one, for another temperature or another value of a parameter, and where that switches the potential of zero of the other branch (`if ($temperature > 320) V(b1) <+ 0; else ...`), the equation is that of the present temperature or value: a sweep of the temperature across 320 K has at each temperature the values of a run at that temperature alone, in ngspice with KLU and with Sparse and in VACASK. The module keeps its own record of that mark in the data of the instance, anew in each set-up, and does not read the array in which it marks the pairs for the simulator, which can hold what an earlier set-up has marked. Without that mark (the other branch is no potential of zero in the instance, or it stays a branch because its flow is read) the equation is the potential across the branch, as before, and so it is for a branch alone with such a potential of zero and for two branches that both have one. With `p1` at 1, 47 Ohm and 1 kV in `b2` and `I(c) <+ 5 * I(b2);` beside them: 106.383 A at `c` with 0.25 V there and 0 A with 0.75 V, in ngspice with KLU and with Sparse and in VACASK, without a message of a failure.
- A source of potential on such a branch in the same evaluation, `V(b2) <+ 330 * I(b2) - 0.66; if (V(c) > 0.5) V(b2) <+ 0;` with `I(c) <+ 5 * I(b2);` beside them, in either order of the two statements: the branch is that source, with the potential of zero and without it. "When solving an analog block during an iteration, multiple contributions to the same potential branch or same flow branch will be additive." (5.6.1.3), and a potential of zero adds nothing. The equation of the unknown is the flow itself only in an evaluation in which the potential of zero is all that the branch is: for that the evaluation knows as well whether a potential that is not the literal zero was contributed to the branch, with no flow behind it. With `p1` at 1 the flow is 2 mA, and 10 mA flow at `c`, with 0.25 V there and with 0.75 V, in ngspice with KLU and with Sparse and in VACASK, with `-s` and without, and no simulator has a message. Between two nodes (`p1` at 0) the branch is the source at both potentials, as before this change.
- The source under a condition of the solution of its own, `if (V(d) > 0.3) V(b2) <+ 330 * I(b2) - 0.66;`, makes four states on the one node. The source alone, and the source with the potential of zero: 2 mA. The potential of zero alone: no flow, by the equation above. Neither: no flow, as before, "If a branch is not contributed to, directly or indirectly, for any particular iteration, and it is not a branch probe, it shall be treated as a flow source with a value of 0." (5.6.1.3)
- A flow contributed between the two, `V(b2) <+ 330 * I(b2) - 0.66; I(b2) <+ 1m * V(b2) + 7u; if (V(c) > 0.5) V(b2) <+ 0;`: "contributing a flow to a branch which already has a value retained for the potential results in the potential being discarded and the branch being converted to a flow source" (5.6.1.3; the compiler warns of it), so the potential of zero is all that the branch is where it is reached. Nothing flows with 0.75 V at `c`, and with 0.25 V the branch is the source of flow, 7 uA and 35 uA at `c`. A flow behind the potential of zero, `V(b2) <+ 330 * I(b2) - 0.66; if (V(c) > 0.5) V(b2) <+ 0; I(b2) <+ 2m * V(b2) + 7u;`, does not discard it (see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero)): with 0.75 V the potential of zero is what the branch is, nothing flows on the one node, and between two nodes the branch is a source of 0 V; with 0.25 V the flow has discarded the source of potential, and the branch is the source of flow.
- A resistance alone in the place of the source, `V(b2) <+ r2 * I(b2);`: with 47 Ohm nothing flows at either potential. With `r2` at 0 the branch is a source of 0 V at both potentials, beside the potential of zero of the other branch: two branches without a resistance between one node, the flow through each of them is not determined, and the equation says `0 = 0`. That is a limit: the matrix has no inverse there. VACASK ends the analysis (`zero pivot @ node 'n1:flow(b2)'`); ngspice warns (`Warning: singular matrix:  check node n1#flow(b2)`), its gmin stepping and its source stepping fail, and it has no operating point with KLU and prints one, with nothing at `c`, with Sparse.
- Not done: where the potential of zero of the branch is known at the set-up, the branch is that potential of zero, as before. With a parameter in the place of `V(c)` (`V(b2) <+ 330 * I(b2) - 0.66; if (p2) V(b2) <+ 0;`) and both parameters at 1 the set-up marks the pair of the flow, the flow is no unknown, and nothing flows at `c`, where the branch under `V(c) > 0.5` has the 10 mA of the source. With `p1` at 0 and `p2` at 1 the branch is the source between its two nodes.
- A branch that is a potential of zero or a source of flow by a parameter, with its flow read, is the same: `if (p1) V(b1) <+ 0; else begin I(b1) <+ 1m * V(b1) + 5u; I(c) <+ 3 * I(b1); end`, and `b2` alike with `p2`, 2 mS, 7 uA and 5. With `p1` at 1 and `p2` at 0 the flow of `b2` is its source's, 7 uA, and 35 uA flow at `c`; with `p1` at 0 and `p2` at 1 it is 5 uA and 15 uA. Both read 0, and nothing flowed at `c`: the pair of such a flow was marked wherever the pair of the two nets was. With both at 1 and with both at 0 it is as before.
- A branch whose own flow is read in every instance stays a branch where it alone is the potential of zero, and its flow goes with the one node where the other branch makes that node: both as before.
- With the flows of both read in every instance, no instance has the one node, as before. With both a potential of zero the two are sources of 0 V side by side, and the equations of the two flows are the same one.

**One node through more than one potential of zero.** Not done. The mark that the evaluation reads is that of the pair of the two nets of the branch, and two nets can be one node without it: through two potentials of zero in a row (`V(a, m) <+ 0; V(m, n) <+ 0;` and `branch (a, n) b2;`), or with each of the two tied to the reference node (`V(n1) <+ 0; V(n2) <+ 0;` and `branch (n1, n2) b2;`, or `ground g; branch (a) b1; branch (a, g) b2;` with the potential of zero of `b1`). Where such a `b2` reaches its potential of zero under a condition of the solution (`if (V(c) > 0.5) V(b2) <+ 0; else ...`), the equation of its flow is the potential across the branch, which says `0 = 0` on the one node: the matrix has no inverse. With 0.75 V at `c`, VACASK ends the analysis in the three modules (`Factorization failed, size=6, rank=3, zero pivot @ node 'n1:flow(b2)'.` in the first, `NaN found in vector, row node 'c'.` in the other two), and ngspice, with KLU and with Sparse, warns of a singular matrix, says that its gmin stepping and its source stepping failed, and then prints an operating point with the values of the one node (nothing at `c`). Every number and message is the same with the compiler before this change. `tie_flow_later_chain` holds the row of the first module as it is, and fails when this is cured.

**A potential of zero by a parameter on a branch to a net that is declared ground.** Not done either. `electrical g; ground g; branch (a, g) b1;` with `if (p1) V(b1) <+ 0; else begin V(b1) <+ 2k * I(b1) + 2m; I(c) <+ 3 * I(b1); end` and 1 V behind 1 kOhm at `a`: with `p1` at 1 the set-up marks the pairs of `a` and of `g` with the reference node and not that of the flow, which stays an unknown with an equation that does not contain it. ngspice with KLU has no operating point (`DC solution failed`); with Sparse it warns of a singular matrix, its steppings fail, and it prints `a` at 0 V and 1 mA from the source; VACASK ends the analysis (`Factorization failed, size=6, rank=3, zero pivot @ node 'n1:flow(b1)'.`). With `branch (a) b1;` in its place the three solve it without a message (0 V, 1 mA), and with `p1` at 0 both forms have 0.667333 V at `a`. All of it is the same with the compiler before this change (see [A net that is declared ground](#a-net-that-is-declared-ground)).

**Equations that cannot hold.** `V(a, n) <+ 0; V(br) <+ 5;` says that the potential between `a` and `n` is 0 V and that it is 5 V, and `V(a, n) <+ 0; V(br) <+ k * V(c);` says that it is 0 V and what `c` makes it. Such a module is not refused, and the compiler has no message for it. The unknown of the flow of `br` stays, with an equation that does not contain it: the equations of the circuit have no solution then, which is the simulator's to say (a matrix without an inverse). Before, the unknown went with the one node and the equation with it: `I(br)` read 0, and nothing showed the contradiction. The tests hold that the unknown is there and nothing more. The simulators say it, with `V(br) <+ 5;` between two terminals and between a terminal and a net of the module: ngspice has no operating point (`Warning: singular matrix:  check node n1#flow(br)`; with Sparse between two terminals it names the branch of its own between them, `n1#tie:a:b#branch`), and VACASK ends the analysis (with the net, `Factorization failed, size=7, rank=2, zero pivot @ node 'n1:flow(br)'.`). That is the form without a condition. Under a condition of the solution ngspice does not fail: with `if (V(c) > 0.5) V(b2) <+ 5; else V(b2) <+ 330 * I(b2) - 0.66;` and `I(c) <+ 5 * I(b2);` beside the potential of zero of another branch, and 0.75 V at `c`, VACASK ends the analysis (`Factorization failed, size=6, rank=3, zero pivot @ node 'n1:flow(b2)'.`), and ngspice, with KLU and with Sparse, warns (`Warning: singular matrix:  check node n1#flow(b2)`), says that its dynamic gmin stepping, its true gmin stepping and its source stepping failed, and then prints an operating point (`Note: Transient op finished successfully`) with 2.5e13 A at `c`: it names the unknown, and it does not fail. `V(b2) <+ 5; if (V(c) > 0.5) V(b2) <+ 0;` is 5 V on the one node at both potentials, by the sum of the contributions: there ngspice has no operating point with either solver, and VACASK ends the analysis. `if (V(c) > 0.5) V(b2) <+ 0; else V(b2) <+ 5;` has a solution with 0.75 V at `c` (the potential of zero, and no flow) and none with 0.25 V (an iteration that begins below 0.5 V begins in the state without one). With 0.75 V ngspice warns of the singular matrix once, steps gmin (`Note: Dynamic gmin stepping completed`) and has the values, with nothing at `c`, and VACASK ends the analysis; with 0.25 V ngspice has no operating point with KLU and prints one with 2.5e13 A at `c` with Sparse, and VACASK ends the analysis. The compiler before this change had an operating point for these three modules at both potentials, in the three simulators and without a message: the flow read 0 in every state.

**What it costs.** An instance that reads the flow of a potential of zero has the net behind it and the flow as unknowns, where it had neither (and a wrong flow). One that does not read it has what it had. Which modules that is, the compiler was asked: 879 Verilog-A files (the models and the test data of this repository, the devices of VACASK, the tests of the ngspice of this work, and the probes of this work), each with `-s` and without, with a count of the potentials of zero that stay a branch for a probe of their flow, of the flows that have a flag, and of the flows of a source of flow between the two nets of a pair of nodes that have none (1758 runs, 1489 of them with a module; 267 end with an error of the compiler, all of them test data of its diagnostics and probes of this work, and 2 are a probe of this work that takes longer than the limit). Two models have any of these. The BSIM4 of VACASK above has its two flows, each with a flag, without `-s`; with `-s` it has no pair of nodes at all. Seven modules of the tests of the ngspice of this work (`tests/osdi/collapse.va`) have a potential of zero whose flow they read: a branch now in the instances that read it. No module has a flow between the two nets of a pair without a flag. The 112 libraries of the models of `integration_tests` and the 517 of the probes have the same bytes as before, and no recorded descriptor of the tests is another.

**The flow of a potential of zero between two terminals.** ngspice makes no node of two terminals, and the loader of the ngspice of this work makes the branch of such a potential of zero itself, with the module's own equation where the module has the current of the branch as a node (`make_ties()` in `osdisetup.c`). With a library of this compiler an instance that reads the current has no pair that is on between the two terminals: the module's equation is the branch, in every simulator. The standard's own form of it, `V(a, b) <+ 0; I(c) <+ 2.0 * I(a, b);`, read 0 A in VACASK with the release v24.0.2mob.

Tests: `tie_flow_collapsible` (10 modules, with `-s` and without: the pairs of nodes that the descriptor has for the simulator, by name; none for a potential of zero whose flow every instance reads or one that reads it under a condition that depends on the solution, the two nets and the flow with the reference node where it is read under a parameter, the same for the flow of a branch beside it, and no pair for such a flow between two ports or a port and the reference node) and `tie_flow_read` (35 modules, each against the module that reads the same flow in another way, in the circuit of the tests of the flow into a port: from a port to a net of the module, between two such nets, to the reference node, on a branch that is declared, in either direction, in front of the potential of zero and behind it, in a variable, in a loop, under a parameter and under a condition that depends on the solution; a resistance or a conductance in the other arm; a flow and a flow of zero behind the potential of zero; two potentials of zero in a row; a branch beside the potential of zero, read always, under a parameter, under a condition that depends on the solution, declared in the other direction, beside a potential of zero under a parameter, beside one whose own flow is read, and beside one that stays a branch for the flow into a port; and a network as that of the BSIM4 of VACASK. The potentials of the terminals and the density of the noise at each terminal, whether the two nets are one node, and how many flows are unknowns of the instance; with r1 at zero and above, with one device and with three in parallel, with `-s` and without.) Before the change 23 of the first 25 modules differed (2956 differences); the two that did not are the two with a resistance in one arm and nothing else that reads the flow, which are one node without the resistance now as then. 19 changes of the code that take one part of this away each make one of the two tests fail.

Tests of a source of potential beside a potential of zero: `tie_flow_beside` (23 modules, each against the module with the flow written out as a number, in the same circuit: the cases and the values above, a source of potential beside a potential of zero whose own flow is read, always and under a parameter, two sources of potential beside one potential of zero, and the three that are as before; the potentials of the terminals and the density of the noise at each terminal at three frequencies, whether the two nets are one node, and the flows that are unknowns of the instance, by name; with one device and with three in parallel, with `-s` and without), `tie_flow_beside_pairs` (13 modules: the pairs of the descriptor by name, and those that the set-up of an instance marks; between two nets of the module, between two ports and from a port to the reference node), `tie_flow_two_ties` (8 modules with two branches that can each be the potential of zero, for the four settings of the two parameters: the two declared alike and against each other, one of them the unnamed branch, to the reference node, with a third branch beside them, with the flow of one and of both read in every instance, and with a potential of zero that is not known at the set-up), `tie_flow_two_ties_pairs` (4 modules, one of them between two ports and one with a potential of zero that is not known at the set-up: the pairs that the set-up marks for the settings of the two parameters) and `tie_flow_no_solution` (4 modules whose equations cannot hold: the unknown of the flow is there).

Tests of a potential of zero that is not known at the set-up beside another one, and of a branch that is a potential of zero or a source of flow: `tie_flow_later` (15 modules, with `-s` and without: the row of the flow of the branch at given values of the unknowns, its residual and its derivatives, where the potential of zero holds and where it does not, in the instances in which the set-up marks the pair of the two nets and in the others; the condition on a potential and on a flow, either branch first in the source, either one declared in the other direction, beside a declared branch and beside the unnamed one, to the reference node, between two ports, beside a potential of zero whose flow is read or that a flow of zero opens, and such a branch alone and two of them, which are as before), `tie_flow_tie_or_flow` (6 modules, as `tie_flow_two_ties` has them) and `tie_flow_tie_or_flow_pairs` (5 modules, as `tie_flow_two_ties_pairs`).

Tests of a source of potential on a branch with such a potential of zero: `tie_flow_later_source` (16 modules, with `-s` and without, as `tie_flow_later` has them: the row of the flow where the source and the potential of zero are reached and where the source alone is, on the one node and on two; the two statements in either order, that branch first in the source, either one declared in the other direction, beside a declared branch and beside the unnamed one in either direction, to the reference node, between two ports, the source under a condition of the solution of its own in its four states, a flow between the two, 5 V, and a resistance of 47 Ohm and of none), `tie_flow_later_source_solved` (9 of them in the circuit, each against the module with the flow written out, as `tie_flow_beside` has them) and `tie_flow_later_source_instance` (the module of two instances with such a branch, one that reaches its potential of zero and one that does not, beside a potential of zero of the module that has them: the rows, and the circuit against the module with the flows written out). `tie_flow_later_more` has more forms of it, by the rows and in the circuit (8 modules: three and four contributions to the branch, the potential of zero inside a `case` statement and inside a `for` loop, the source inside a `for` loop, a source that is not linear in the flow, and the unnamed branch with its potential of zero or its source written in the other direction), and `tie_flow_later_flow_behind` a flow behind the potential of zero (the rows on the one node and between two nodes, and the module in the circuit). `tie_flow_later_chain` holds a limit as it is (one node through two potentials of zero in a row, above).

Test of the state of the last set-up: `tie_flow_setups` (5 modules, with `-s` and without: one instance that is set up two and three times, with the potential of zero of the first branch on and off by the temperature, above 320 K and below it, and by a parameter of the instance, the two branches declared in the other direction, and a branch that is a potential of zero whose flow is read behind a set-up with the one node; the caller keeps the array of the pairs as it is between the calls, clears it and joins what it held, or clears it. Each call marks the pairs of its own state and clears none, and the rows of the flows are those of the state of the last call, with the nodes of that call.)

In the simulators (`local-probes/ngspice-ver_55/tie-flow-beside`; the ngspice fork at its builds `eb6233224` and `18387a277` with KLU and with Sparse, and VACASK; with `-s` and without): eight modules with the two nets as two terminals, as a terminal and a net of the module and as a terminal and the reference node, the operating point against hand values. A source of potential beside a potential of zero with ten pairs of `r` and `e` (1 mOhm to 1 GOhm, 7 nV to 1 kV in both signs, and no `e`), between two terminals also a DC sweep and AC at 1 kHz; the potential of zero under a parameter; two branches that can each be it, in the four settings; the second one under a condition of the solution, in its four states; that one with a source of potential on the branch as well, behind its potential of zero and in front of it, in the four states (2 mA on the one node); a potential of zero or a source of flow by a parameter, in the four settings; and 5 V on one node (not to the reference node), where no operating point and the message of the singular matrix are what is expected. Wherever a solution is expected, a line of the simulator about a failure, a singular matrix or a stepping fails a check, also where the values are right. And the state of the last set-up, between a terminal and a net of the module: the potential of zero of the first branch above 320 K, or below it, beside the second branch under a condition of the solution, in a run at each of five temperatures from 27 C to 67 C, and in one run that is set up at one end and sweeps the temperature to the other, up and down. At every temperature the sweep has the values of the run at that temperature alone, and those by hand.

The probes of this work and the reference set, each source compiled with `-s` and without: every library has the bytes that it had before this change. (A source that does not compile, or not within the time limit, does so neither before nor now.)

A flow probe
============

```verilog
I(c) <+ 2.0 * I(a, b);
```

with nothing contributed to the branch between `a` and `b`. "If no value is specified for either the potential or the flow, the branch is a probe. If the flow of the branch appears in an expression anywhere in the module, the branch is a flow probe, otherwise the branch is a potential probe." and "The branch potential of a flow probe is zero (0)." (Verilog-AMS 2023, 5.4.2.1) The statement is the source that a current controls: `a` and `b` are at one potential, and the flow of the branch is what the rest of the circuit sends through it.

Such a branch was an open one, and its flow read 0 A, with the warning `Current probe always returns zero` and the note `branches are open circuted by default`. It is so in the release v24.0.2mob. Measured in ngspice (with KLU and with its other solver) and in VACASK, with 3 V at `a`, 1 kOhm from the net behind the probe to `b` and 1 kOhm from `b` to the reference node: 1.5 mA flow, and the module sends 3 mA into `c`. With the release v24.0.2mob no current flows into `a`, and none into `c`.

**A flow probe is the branch with `V(a, b) <+ 0;`**, in every instance. Each branch whose flow is read somewhere in the module and that no statement of the module contributes to has a potential of zero at the end of the analog block, where all the probes and all the contributions of the module are known. What holds for the statement holds for it (see [The flow of a potential of zero](#the-flow-of-a-potential-of-zero)): an instance that reaches a probe of the flow has the branch, a source of 0 V with its flow as an unknown, and one that reaches none (`if (sense) I(c) <+ 2.0 * I(a, b);` with `sense` at 0) has one node for the two nets. The branch is a short in both: "anywhere in the module" is said of the module, and not of the instance. The module has the nodes, the pairs of nodes for the simulator and the entries of the matrix of the module with the statement.

A probe is one whatever is done with its value: in a variable that nothing reads, and as the second argument of `ddx()`, the unknown of a derivative.

**A branch with a contribution somewhere in the module is no probe**, also in an instance that reaches none of its contributions: "If a value is not assigned to a branch, and it is not a probe branch, the branch flow is set to zero (0)." (5.4.4) `if (on) I(a, b) <+ V(a, b) / r; x = I(a, b);` is open with `on` at 0, as it was. The unnamed branch between two nets is one branch in both directions, and a branch that is declared is another one (3.12): a contribution to the one makes no source of the other.

**A short across a branch** (the lint `trivial_probe`, L017, a warning by default: the name and the number of the warning above).

```verilog
branch (a, b) res;
...
I(res) <+ V(res) / 1k;
I(c) <+ 2.0 * I(a, b);
```

reads the flow of the unnamed branch where that of `res` is meant. Nothing is contributed to the unnamed branch: it is a flow probe, and the resistance has a short across it. That was no warning: the warning above was for two nets that no branch of the module has a contribution between.

```
warning[L017]: a flow probe is a short across a branch with a contribution
   --> /flow_probe.va:44:23
   |
44 |         I(c) <+ 2.0 * I(a, b);
   |                       ^^^^^^^ nothing is contributed to the unnamed branch between 'a' and 'b': it is a flow probe, with a potential of zero
   |
   = help: branch 'res' is between the same two nets and has a contribution
   = help: the flow of that branch is I(res)
   = info: "The branch potential of a flow probe is zero (0)." (Verilog-AMS 2023, 5.4.2.1)
   = trivial_probe is set to warn by default
```

Each probe of such a flow has the warning. `--allow trivial_probe` (`-A`) turns it off, and so does `(* openvaf_allow = "trivial_probe" *)` in front of the statement. A flow probe between two nets that no other branch of the module has a contribution between has no message: it is what the standard writes.

**The potential of a flow probe** (the lint `probe_potential_and_flow`, L024, an error by default). "Using both the potential and the flow of a probe branch is illegal." (5.4.2.1)

```
error[L024]: both the potential and the flow of a probe branch are used
    --> /flow_probe.va:137:33
    |
137 |         I(c) <+ 2.0 * I(a, b) + V(a, b) / 1k;
    |                       -------   ^^^^^^^ the potential of the unnamed branch between 'a' and 'b', which nothing is contributed to
    |                       |
    |                       its flow is read here: the branch is a flow probe, with a potential of zero
    |
    = info: "Using both the potential and the flow of a probe branch is illegal." (Verilog-AMS 2023, 5.4.2.1)
    = help: a branch with a contribution is a source, and both its potential and its flow can be used
    = probe_potential_and_flow is set to deny by default
```

Each probe of the potential of such a branch has the error. The potential of the unnamed branch and the flow of a branch that is declared between the same two nets are those of two branches, a potential probe and a flow probe, and no error. With the lint as a warning or allowed (`--warn probe_potential_and_flow`, `(* openvaf_warn = "probe_potential_and_flow" *)`) the branch is the flow probe, and its potential is zero. An access that the branch does not have (the flow of a branch of a discipline without one) is an error of its own, and no probe.

Both lints are about the body of one module, as the warning above was.

**What it changes.** No model at hand has a flow probe. The compiler was asked about the 879 Verilog-A files of [The flow of a potential of zero](#the-flow-of-a-potential-of-zero), before the change and behind it. Before it, the warning above (for a probe between two nets that no branch of the module has a contribution between) is in one of them, a test of the diagnostics of the compiler, at an access that is an error. Behind it, the new warning is in one probe of this work (`repeat (I(br)) ...` with a contribution to the unnamed branch between the nets of `br`, in a file that is compiled and not simulated), the error in one test of the diagnostics of the compiler (`ui/ddx.va`, with `ddx(1.0, V(a))` and `ddx(1.0, I(a))` in one module; it has the old warning allowed by an attribute), and every file ends with the status that it ended with before. The 112 libraries of the models of `integration_tests` have the same bytes as before, and 515 of the 517 of the probes: the two others are that one probe, with `-s` and without.

Tests: `flow_probe_read` (27 modules, 23 with a flow probe and 4 with a branch that is none, each against a module that has the potential of zero as a statement and reads the same flow in another way, in the circuit of the tests of the flow into a port: from a port to a net of the module, between two such nets, between two ports, to the reference node, on a branch that is declared, in either direction and in both, in a variable, in a variable that nothing reads, in a loop, under a parameter in either arm, under a condition that depends on the solution, beside a branch with a conductance and beside a source of flow, two in a row, behind a potential of zero, as the argument of `ddt()` and as the potential of a source; the potentials of the terminals and the density of the noise at each terminal, whether the two nets are one node, and how many flows are unknowns of the instance; with r1 at zero and above, with one device and with three in parallel, with `-s` and without), `flow_probe_pairs` (7 modules with the pairs of the descriptor by name, and 29 against the module with the statement in front of the same statements: the same nodes, pairs and entries of the matrix), and `ui/flow_probe.va` for the two lints (18 modules, with the line of each warning and of each error marked in the source, and no other line with one). Before the change the 23 modules with a flow probe differed from their twins (4048 differences) and the 4 others did not. 17 changes of the code that take one part of this away each make one of these tests fail. In ngspice with both solvers and in VACASK: 18 modules, with 1 mV and 3 V at `a`, with 1, 3 and 250 devices in parallel, with `-s` and without, the currents into `a` and into `c` against their formulas: 1694 checks, none of them wrong; with the release v24.0.2mob, without `-s`, 630 of 841 are.

A contribution that discards another
====================================

```verilog
I(sbulk, bi) <+ V(sbulk, bi) * grbps;                       // a resistance, as a flow
// ...
V(bi, sbulk) <+ white_noise(4 * `P_K * T * rbps, "Rbulk");  // its noise, as a potential
```

"When solving an analog block during an iteration, multiple contributions to the same potential branch or same flow branch will be additive. However, contributing a flow to a branch which already has a value retained for the potential results in the potential being discarded and the branch being converted to a flow source. Conversely, contributing a potential to a branch which already has a value retained for the flow results in the flow being discarded and the branch being converted into a potential source." (Verilog-AMS 2023, 5.6.1.3)

The two statements above are one branch, so the second one discards the first: the branch is a source of 0 V with noise, and the resistance is gone. The compiler did that before as well, as the standard has it, and said nothing. It now says so, with the lint `contribution_discarded` (L023), a warning by default:

```
warning[L023]: a potential is contributed to a branch that a flow was contributed to: the flow is discarded
      --> /bsim4.va:12507:9
      |
12394 |         I(sbulk,bi) <+ V(sbulk,bi) * BSIM4grbps;
      |         ---------------------------------------- the flow that is contributed here is discarded
      .
12507 |         V(bi, sbulk) <+ white_noise(4 * `P_K * T * BSIM4rbps, "Rbulk");
      |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ this potential makes the branch a source of potential
      |
      = "contributing a potential to a branch which already has a value retained for the flow results in the flow being discarded and the branch being converted into a potential source" (Verilog-AMS 2023, 5.6.1.3)
      = help: contribute both as flows or both as potentials: the noise of a resistance that is a flow is a flow as well, I(a, b) <+ white_noise(4 * `P_K * $temperature / r);
      = contribution_discarded is set to warn by default
```

The other direction, a flow behind a potential, has the same warning with the two words exchanged. `--allow contribution_discarded` (`-A`) turns it off, `--deny contribution_discarded` (`-E`) makes it an error (no library, exit status 65), and `(* openvaf_allow = "contribution_discarded" *)` or `(* openvaf_deny = "contribution_discarded" *)` in front of the statement or of the module does the same for that statement or module. The warning is the same with `-s` and without.

**What is reported.** A contribution at which a contribution of the other kind to the same branch may be retained: on some path through the statements of the analog block the other one runs before it, and nothing between them discards it. Every such contribution is named, the first three with a label.

- The conditions are not evaluated (but for an integer literal). The two branches of one `if` and the arms of one `case` are different paths, so a switch (`if (closed) V(p, n) <+ 0; else I(p, n) <+ 0;`, or `if (source) V(a, b) <+ 1.0; else I(a, b) <+ 1m;`) has no warning. Two statements under two conditions that exclude each other in two `if` statements are on one path here: `if (m == 1) I(a, b) <+ x; if (m == 2) V(a, b) <+ y;` has the warning. Written as `if ... else if`, or with a `case`, it has none.
- A potential of the literal zero does not count, in front or behind: it makes one node of the two nets, and what flows between them is nothing (see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero)). Nor does a flow of the literal zero, which is the statement of an open switch and is there to discard the potential.
- A pass of a loop discards what the pass before it has contributed. `break` and `continue` end a path: what is contributed in front of a `break` is retained behind the loop and in no later pass.
- The unnamed branch between two nets is one branch in both directions, and a branch that is declared is another one ("There shall be at most one unnamed branch between any two nets or between a net and implicit ground (in addition to any number of named branches).", Verilog-AMS 2023, 3.12): `I(a, b) <+ x; V(br) <+ y;` with `branch (a, b) br;` has no warning.

**The BSIM4 of the integration tests.** The model is distributed with `` `define __XYCE_VAMS__ `` ("Indicate Xyce is the simulator used here, comment it out if runs with other simulator"), and the copy in the devices of VACASK has it as well. With it the five resistances of the body network are flows, and their noise is the five potentials above: five warnings. With `rbodymod=1` or `2` the five branches are sources of 0 V, in rings, and ngspice reports `singular matrix` with KLU and with Sparse, for the library of this compiler without `-s` and with it, and for that of the release v24.0.2mob. What it prints after its transient fallback is not the model: a supply of 1 V behind 1 kΩ at the drain, 1 V at the gate and -0.3 V at the bulk give -1.38526e-04 A in the supply and 8.83e-07 A in the bulk source without `-s` (-1.38545e-04 A and 8.90e-07 A with it), where the model has -1.36304e-04 A and 1.46e-12 A.

Two ways of writing what is meant, both measured in the same circuit with the three libraries: the same -1.36304e-04 A for `rbodymod` 0, 1 and 2, without a word from ngspice.

- The define taken out (`// `define __XYCE_VAMS__`): the resistances are potentials, as their noise is. That source has one warning of its own: the gate resistance is then a potential (`V(g, gm) <+ I(g, gm) / grgeltd;`), and its noise for `rgatemod=3` is a flow in any case (`I(gm, g) <+ white_noise(...)`), which discards it. With `rgatemod=3` the gate floats, and ngspice reports `singular matrix` with each of the three libraries; after its transient fallback the supply has -7.94e-07 A (without `-s`, with this compiler and with the release v24.0.2mob).
- The define kept, and the noise of the five resistances as flows (`I(bi, sbulk) <+ white_noise(4 * `P_K * T * BSIM4grbps, "Rbulk");`): no warning, and `rgatemod=3` has the -1.36304e-04 A as well. The eleven sets of parameters of the probe below (the choices of the body network, of the gate network and of the series resistances) have a solution each.

The model file is not changed here: it is the model as others have it.

**Which models have the warning.** Of the 878 Verilog-A files on the machine of this work (the models of `integration_tests`, the devices of VACASK, the tests of ngspice, the test data of the compiler and the models of the probes) the three copies of the BSIM4 have it, five times each, and the file of the tests of the lint. No other file has it. (Two of the 878 are refused before the lints run.)

**Limits.**

- The standard is not departed from: the flow is discarded, as before. Only the warning is new, and no library changes.
- What is contributed in an `if` whose condition is always false for the parameters of an instance still counts.
- Only the literal zero is a zero: `V(a, b) <+ 0 * x;` counts as a potential.

Tests: `contribution_discarded.va` in `openvaf/test_data/ui` (16 modules: the two directions, the same kind in both directions, switches with `if` and `case`, the two zeros, a declared branch, a branch to the reference node, paths, loops, `break` and `continue`, literal conditions, a `case` with a default, several discarded contributions, and the levels of the lint by attribute; a line with the comment `// warns: contribution_discarded` gets exactly one warning, a line with `// denied:` one error, and no other line gets one: 19 warnings and one error, compiled with `-s` and without), `contribution_discarded_nested_loops` (24 loops around the two statements: the time does not double with every level), and the snapshot `integration_tests/BSIM4/frontend.log` with the five warnings of the model. Each of ten changes to the analysis (the other kind not discarded, a zero counted, the direction of the branch, the path of `then`, the pass before, the default of a `case`, `break`, `continue`, what a `break` leaves behind the loop, a literal condition) fails the test of the lines. Probe `compact-full` in ngspice: the BSIM4 as it is distributed with its five warnings and no result with `rbodymod=1` and `2`, and the two sources above, each compiled with `-s` and without, and against each other (the currents, the gain and the noise of 9 sets of parameters with the two solvers).

The noise of a branch whose flow is an unknown
=============================================

```verilog
I(a, b) <+ V(a, b) / r + white_noise(4.0 * `P_K * $temperature / r, "rs");
pwr = I(a, b) * V(a, b);                 // the flow is read

if (r > 0.0) I(a, b) <+ V(a, b) / r + white_noise(4.0 * `P_K * $temperature / r, "rs");
else V(a, b) <+ 1m;                      // a flow in one arm, a potential in the other
```

The flow of a branch is an unknown of the module where the module reads it (in a variable, in a condition, in another contribution), and where the branch is a flow in one arm of an `if` and a potential in the other. The noise of such a branch is in the row of that unknown. The flow is that of one of the devices in parallel (`$mfactor`): the rows of the two nets have it times the multiplier. The noise of the flows of m devices has m times the power of one, which is one m-th of that power in the flow of one of them; the noise of the potential of m devices in parallel has one m-th of the power as well. Both are had with one sqrt(m)-th of the factor of the source.

The noise of a flow was multiplied with sqrt(m) there, as it is on a branch whose flow is no unknown, where the noise is in the rows of the nets: m devices had m * m * m times the noise power of one, an output noise that is m times too large. The release v24.0.2mob gives the same. With one device nothing was wrong, the noise of a branch that nothing reads was right, and so was the noise of the potential of a branch.

In the circuit of the probe (a source behind a resistor without noise at each of three terminals, the noise at one of them), for `I(a, b) <+ V(a, b) / 2.0 + white_noise(1e-18, "w"); I(b, c) <+ V(b, c) / 4.0;` with `ia = I(a, b);` behind it, and the same for `if (r1 > 0.0) I(a, b) <+ V(a, b) / r1 + white_noise(1e-18, "w"); else V(a, b) <+ 1e-3;` with `r1` at 2:

| Devices in parallel | Before, and the release v24.0.2mob | Now, and the module that does not read the flow |
|---|---|---|
| 1 | 6.31579e-10 V/sqrt(Hz) | 6.31579e-10 |
| 3 | 1.26315e-09 | 4.21051e-10 |
| 10 | 2.15610e-09 | 2.15610e-10 |
| 250 | 9.14617e-09 | 3.65847e-11 |

ngspice with KLU, ngspice with Sparse and VACASK agree in the digits shown.

A potential of zero in the other arm (`else V(a, b) <+ 0;`) makes no unknown of the flow: the simulator makes one node of the two nets, and the branch is a flow where it is not zero. It does where the module reads the flow, and where the potential of zero stays a branch for the flow into a port (see [The flow into a port](#the-flow-into-a-port)): a series resistance with thermal noise between two ports of a module that reads the flow into one of them. That is how this was found, by the generated modules of `port_flow_noise_generated`; the flow that is read was found from the libraries of real models that the first correction changed.

**Real models.** Of the 629 recorded libraries (the models of the integration tests and the modules of the probes, with `-s` and without), 7 have other bytes than before the two corrections, and 622 are the same. The 7 are of four models:

- MVSG_CMC, with `-s` and without: the thermal noise of its contact resistances is in the rows of flows (`noise "rcd" (flow(d,drc), gnd)` in its recorded description, and `rcs`).
- PSP103, with `-s` and without: its induced gate noise is on a branch whose flow the channel reads (`I(NOII)`; `noise "igig" (flow(NOII), gnd)`).
- ASMHEMT, with `-s` and without: the noise of its channel is on a branch whose flow an output variable reads (`idisi = I(di,si);`; `noise "flicker"` and `noise "thermal"` at `(flow(di,si), gnd)`).
- BSIM4 with `-s` only. Why was not looked up: the description of a model is recorded without `-s`.

Three devices in parallel are one circuit, written as three instances or as one instance with `m=3`. The noise at the drain in ngspice, with a supply behind a resistor at the drain:

| Model | Three instances, either compiler | `m=3`, this compiler | `m=3`, the release v24.0.2mob |
|---|---|---|---|
| MVSG_CMC (`noisemod=1 kf=0 shs=0 shd=0`; 0.05 V behind 1 Ohm, the gate at 0 V) | 1.1517231e-10 V/sqrt(Hz) | 1.1517231e-10 | 1.4386332e-10 |
| PSP103 (its defaults; 1 V behind 1 kOhm, the gate at 1 V), at 1 kHz | 5.8630430e-09 | 5.8630430e-09 | 6.8877812e-09 |
| the same, at 1 MHz | 5.0937678e-09 | 5.0937678e-09 | 6.2460863e-09 |
| ASMHEMT (`tnmod=1 tnsc=1e37`; 10 V behind 100 Ohm, the gate at -2 V) | 1.7659355e-09 | 1.7659355e-09 | 3.8512050e-09 |

The contact resistances of MVSG_CMC show in the linear region with its flicker and shot noise off; the noise of the channel of ASMHEMT is off by default (`tnmod`) and is above the noise of the load with `tnsc` at 1e37 only. The current of the supply is the same in all four columns.

Tests: `noise_switch_branches` (11 modules with such a branch, each against the module in which the flow of the branch is no unknown, in the circuit of the tests of the flow into a port: the density of the noise at each terminal at three frequencies, in all and for the sources of each name, for one device and for three in parallel, with `-s` and without; before, 186 differences in the 5 modules whose branch is a flow that can be a potential, and 150 in the 4 whose flow is read). In the simulators: `local-probes/ngspice-ver_55/switch-noise/run.py` (13 such pairs, among them the series resistance between two ports and a resistor whose power a variable has; with 1, 3, 10 and 250 devices in parallel; the currents of the sources and the noise at five frequencies; ngspice with KLU and with Sparse, and VACASK; with `-s` and without: 650 checks; and the four models above as one instance with `m=3` against three instances, in ngspice with KLU and with Sparse: 36 checks, and 2 limits for BSIM4 with `-s`, which carried no current at all there, with one instance as with three, something that these corrections did not make; it is corrected since (see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero)), and the 2 limits are 4 checks: 690 in all. The release v24.0.2mob, which has no `-s`, fails 93 of the 325 checks of the pairs: 9 of the pairs with 3, 10 and 250 devices, and one pair with every count, whose reference has no noise there, see [An operator in the argument of ddt, and the noise of a source with an unknown of its own](#an-operator-in-the-argument-of-ddt-and-the-noise-of-a-source-with-an-unknown-of-its-own)).

The parameters of an instantiation, `$param_given` and `$port_connected`
========================================================================
`$param_given`: "The return value shall be one (1) if the parameter was overridden, either by a defparam statement or by a module instance parameter value assignment, and zero (0) otherwise." `$port_connected`: "The return value shall be one (1) if the port was connected to a net (by order or by name) when the module was instantiated, and zero (0) otherwise. Note that the port may be connected to a net that has no other connections, but $port_connected() shall still return one." For both, "the value is fixed during elaboration" (Verilog-AMS 2023, 9.19).

```verilog
module unit(p, n, s);
    inout p, n, s;
    electrical p, n, s;
    parameter real g = 1u;
    analog begin
        if ($param_given(g)) ...
        if ($port_connected(s)) ...
    end
endmodule
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    unit #(.g(2u)) x1(a, b);   // in x1: $param_given(g) is 1, $port_connected(s) is 0
    unit x2(a, b, c);          // in x2: 0 and 1
endmodule
```

In the module of an instance the two functions have the value that the instantiation gives them:

- `$param_given(g)` is 1 where the instantiation assigns `g`: by order, by name or by an alias, and with any expression. `#(.g(k))` assigns it whether the simulator gives `k` or not. A name without a value, `.g()`, assigns nothing. `$param_given` of an alias is that of its parameter: with `aliasparam ga = g;`, `$param_given(ga)` is 1 for `#(.g(4.0))` and for `#(.ga(4.0))`, through any number of levels (`400.0 + 10.0 * $param_given(ga)` and `g`: 414 S; 404 S before, with compiler `a13644ed`, without a message).
- A parameter that the instantiation does not assign is, as before, a parameter of the compiled module with the name of the instance in front of its own (`x1__g`), and a netlist can set it on the model line. `$param_given(g)` of that instance is 1 where it does.
- `$port_connected(s)` is 1 where the instantiation connects the port, by order or by name: to a port of the module that has the instance, to a net of it, to a bit of a bus. Whether anything else is at that net, and whether the simulator connects that terminal, does not count: in the example of the standard "the filter for vout_q of clk2 is implemented, because it vout_q is connected on clk2's instantiation line". It is 0 for a port that the list leaves out, for an empty place (`unit x1(a, b, );`) and for a name without a net (`.s()`). For a bit of a bus port, `$port_connected(d[0])`, it is what it is for the port.
- The functions keep these values in the default value of a parameter and of a local parameter of the instantiated module (`parameter real seen = $param_given(g) ? 8m : 0.0;`), and in a value that this module assigns to a parameter of an instance of its own (`unit #(.g($param_given(q) ? q : 9u)) u(p, n, t);`), through any number of levels.
- In a module that is compiled by itself, and in the module that has the instances, the simulator answers the two functions, as before.

Before (compiler `3d93b73c`), `$param_given(g)` in an instance asked whether the simulator had set `x1__g`, and was 0 for a parameter that the instantiation assigns. `$port_connected(s)` asked whether the simulator had connected the terminal that the port is connected to; for a port that is left open or connected to a net of the module it was an error at a line of the text that the compiler makes of the modules (`expected a port reference but no direction was declared for net 'x1__open__s'` at `pc.va__elaborated.va:160:13`). Of 36 modules with one or two instantiations, 7 were right, 12 were another circuit, in ngspice with KLU and with Sparse and in VACASK alike and without a message, and 17 did not compile.

The parameter assignments. "list_of_parameter_assignments ::= ordered_parameter_assignment { , ordered_parameter_assignment } | named_parameter_assignment { , named_parameter_assignment }" (Syntax 6-2). "The parameter expression is optional so the instantiating module can document the existence of a parameter without assigning anything to it. The parentheses are required and in this case the parameter retains its default value. Once a parameter is assigned a value, there shall not be another assignment to this parameter name." (6.3.3) An alias "allows an alternate name to be used when overriding module parameter values", and "it shall be an error to specify an override for a parameter by its original name and one or more aliases, or by more than one alias, regardless of how the override is done" (3.4.7).

- An alias names its parameter in an instantiation: with `aliasparam trise = dtemp;`, `nmos2 #(.trise(5)) m1(.d(d), .g(g), .s(s), .b(b));` (the example of the standard). Before: `module 'nmos2' has no parameter named 'trise'`.
- A name without a value, `#(.g(), .h(4u))`, leaves `g` at its default value. Before: a syntax error.
- `#(4u, .h(5u))`, by order and by name, is an error: `instance 'x1' of module 'res' assigns its parameters by order and by name`. Before, the value that stands by order was dropped without a word, and `g` kept its default value.
- A parameter that is assigned twice is an error: `#(.g(4u), .g(5u))` (before, the last value was taken without a word), by its name and by an alias, or by two aliases: `parameter 'g' of module 'res' is assigned more than once (instance 'x1'): by its aliases 'conductance' and 'gg'`. A name that stands twice is an error also where one of the two has no value.
- Each of these errors is reported once, at the line of the instantiation in the file as it is written.

Not supported: a hierarchical system parameter of an instance, `res #(.$mfactor(4)) x1(a, b);` (6.3.6), also by an alias (`aliasparam m = $mfactor;` with `#(.m(4))`). It is an error that says so: `the hierarchical system parameter '$mfactor' of an instance cannot be set (instance 'x1')`. An instance has the `$mfactor` of the module that it is in. Before, the first was a syntax error and the second "no parameter named 'm'". The `defparam` statement is not supported either: it is a syntax error.

Checked in ngspice with KLU and with Sparse and in VACASK, with `-s` and without, against conductances that say what the instantiation told the module (`local-probes/ngspice-ver_55/instance-detect`, 336 checks): by name, by order, a port left open by order and by name, a parameter and a net of the module with the instance, a terminal that the netlist leaves out, a parameter of the instance that the netlist sets, arrays of 2 and of 64 instances, two and three levels, a statement and a branch that the function switches (a short where the parameter is not assigned), escaped names, the bits of a bus port, a string parameter, a module with 40 parameters of which the instantiation assigns 14 by name or 17 by order, an alias, a name without a value; the module by itself with what the netlist tells it; and 12 parameter lists that are refused. ngspice 45.2 has the same currents with these libraries: the compiler works the functions out.

Tests: `instances_detection` (24 instantiations, with `-s` and without, by the current at every node; before, 46 differences in 18 of the 24), `instances_parameter_lists` (13 lists that are right and 13 that are refused; before, 28 differences in 14 of the 26), and in `hir` `the_hierarchy_detection_functions_of_an_instance` (the text that the compiler makes of the modules) and `parameter_assignment_errors_are_reported` (each message, once, at its line).

An array parameter of an instantiated module
============================================

"Verilog-AMS HDL includes behavioral extensions which utilize arrays. It requires these arrays be initialized in their definitions and allows overriding their values, as with other parameter types." "An array assigned to an instance of a module to override the default value of an array parameter shall be of the exact size of the parameter array, as determined by its declaration." (Verilog-AMS 2023, 3.4.4) "Here are the contexts in Verilog-AMS where an array assignment pattern is allowed;", among them "Parameter array assignment in an instantiation" (4.2.14).

```verilog
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(p, n) <+ (($param_given(arr) ? 1000.0 : 0.0) + arr[0] + 10.0 * arr[1]) * V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 3.0;
    parameter real parr[0:1] = '{5.0, 6.0};
    leaf x1(a, b);                                  // x1__arr with 1 and 2: 21 S, and 1000 S more if the simulator sets it
    leaf #(.arr('{g, 2.0 * parr[1]})) x2(a, b);     // by name: x2__arr with 3 and 12, 1123 S
    leaf #('{4.0, 5.0}) x3(a, b);                   // by order, where the array takes one place: 1054 S
    analog I(a, b) <+ x2.arr[1] * 1.0e4 * V(a, b);  // an element by a path
endmodule
```

- An array parameter of an instance is one parameter of the compiled module, with the name of the instance in front of its own and with all its values: `x1__arr`, `x_0__arr` for `x[0]` of an array of instances, `x1__y__arr` through two levels.
- The compiled module is the one that is written out by hand with these names: the parameters of the descriptor, the values and the given flags, the nodes, the residuals and the Jacobian are the same, with `-s`, without and with `-O 0`. That is so for arrays of reals, of integers and of strings, with 1, 2 and 300 elements, with two ranges, a descending range and negative bounds, and for what reads them: an index that is a parameter, a loop variable or a genvar, the default value and the range of another parameter, an analog function, `laplace_nd`, an alias.
- Before (compiler `2e31f521`) the array of one instance had its own name in the compiled module (`arr`), and a second instance of the module was an error at a line of the text that the compiler makes of the modules (`'arr' was already declared in this scope`).
- An instantiation gives the array by an assignment pattern, by name, by an alias or by order. The elements are constant expressions of the module that has the instance, and a replication (`'{2{3.0}}`) is such a pattern. The compiled module has the array with these values as its default values.
- `$param_given(arr)` in the instance is 1 where the instantiation gives the array, and is otherwise what the simulator says of `x1__arr`. With an element, `$param_given(arr[0])`, it is what the simulator says of the array, also where the instantiation gives it.
- An element is read by a path: `x1.arr[1]`, `x[1].arr[0]`, `x1.y.arr[1]`, `top.x1.arr[1]`, and `x1.c[0][1]` for two ranges. Its index is one that the compiler works out where it is written, without a parameter and without a variable: an integer literal, an expression of literals (`x1.arr[1-1]`), a genvar of a loop (`x1.arr[i]`), a macro that is one of these, and a negative literal in a range that starts below zero (`x1.arr[-1]` of `arr[-1:1]`).

What is refused, each with one error at the line of the instantiation in the file as it is written:

- A pattern of another size: `the array parameter 'arr' of module 'leaf' has 2 elements and is assigned 1 value (instance 'x1')`, with the sentence of the standard. For an array with two ranges the message names the range (`has 3 elements in its second range and is assigned 2 values there`).
- A value that is no pattern: `the array parameter 'arr' of module 'leaf' is assigned a value that is not an assignment pattern (instance 'x1')`. An array of the module that has the instance, `#(.arr(parr))`, is such a value: it is not supported, write `'{parr[0], parr[1]}`. A pattern in parentheses is such a value as well (`#(.arr(('{3.0, 4.0})))`), as it is none in the declaration of an array (`parameter real arr[0:1] = ('{3.0, 4.0});`: `the default of an array parameter is not an assignment pattern`).
- A pattern for a parameter that is no array, also in parentheses, however many there are (`#(.g(('{1.0, 2.0})))`): `parameter 'g' of module 'leaf2' is not an array and is assigned an assignment pattern (instance 'x1')`. Before, `type mismatch: expected real value but found real[0:1] value` at a line of the text of the compiler.
- By order, a number at the place of an array (the message of a value that is no pattern), and more values than the module has parameters, of which an array is one: `instance 'x1' of module 'leaf' has 4 positional parameter override(s), but 'leaf' only declares 2`. Before, every element was a place by order: `leaf #(5.0, 6.0, 7.0, 8.0) x1(a, b);` for a module with `g` and `arr[0:2]` compiled, and the array kept its default values without a word.
- A local array: `'arr' is a local parameter of module 'leaf' and cannot be set (instance 'x1')`.

Two errors are found where the instances are flattened, and are reported at the name of the instance and at the name in the connection. A name of the module with the instance that is the name the array gets: `array parameter 'arr' of instance 'x1' (module 'leaf') and parameter 'x1__arr' of module 'top' both have the name 'x1__arr' where the instances are flattened: rename the instance or that item of the module`. A name `arr` there is no such name: both exist. A port that is connected to the name of an array parameter: `'arr' is a parameter of module 'top', not a net`.

A name of the module that is spelled like an element of an array of an instance where the instances are flattened (`` parameter real \x1__arr[0]  = 3.0; `` beside `leaf x1(a, b);`) is refused in the same way, at the name of the instance: `parameter 'arr[0]' of instance 'x1' (module 'leaf') and parameter 'x1__arr[0]' of module 'top' both have the name 'x1__arr[0]' where the instances are flattened: rename the instance or that item of the module`. So for a local array and for an array variable of the instance (`variable 'z[0]' of instance 'x1' (module 'leafv') and variable 'x1__z[0]' of module 'top' ...`), through two levels (`instance 'x1.y'`), and the other way round, for a name of the instance (`` \arr[0] ``) beside an array `x1__arr` of the module. Before (compiler `2e31f521`) the name beside an array parameter was refused with this message, and beside an array variable it was not: with the name declared first the module compiled, and what read the name read the element; with the instantiation first it was `'x1__arr[0]' was already declared in this scope` at a line of the text that the compiler makes of the modules. An index outside of the range (`` \x1__arr[2] ``) is no element: both exist. The rule for a module without instances is in [Escaped identifiers](#escaped-identifiers).

A name that a named block of the module declares is held against the names of the instances as well, in a block at any depth (a block of a block, the named block of a genvar loop) and for everything that a block declares (a variable, a parameter, a `localparam`, an array, a block). `` real \x1__arr[0] ; `` in the block `blk` of `top` beside `leaf x1(a, b);` is `parameter 'arr[0]' of instance 'x1' (module 'leaf') and variable 'x1__arr[0]' of block 'blk' of module 'top' both have the name 'x1__arr[0]' where the instances are flattened: rename the instance or that item of the module`, at the name of the instance; so is `real x1__g;` in the block beside a parameter `g` of the instance. It is refused whether or not the block reads the item of the instance. Before, the path `x1.arr[0]` inside of such a block read the variable of the block, without a word (7721 S where the text says 7121 S; `x1.g` beside `real x1__g;` 7702 S for 7202 S, with compiler `2e31f521` as well), and read outside of the block it was the element. What stays: a variable or an argument of an analog function of the module with such a name (a path is refused in a function: `'x1' was not found in the current scope`), such a name in a block of a module that is not the one of that instance (a module of the file that is not instantiated, or an instance beside: `real x1__g;` in a block of `other x2`), and an index outside of the range. Such a name in a block or in a function of the module of the instance itself is the next paragraph.

**A name of an inner scope of an instantiated module.** The text of an instance is written with the names that its items get (`g` of the instance `x1` is `x1__g`), so a name that a named block or an analog function of the module of the instance declares is held against those names too. `real x1__g;` in the block `lb` of `leaf`, beside its parameter `g` and with `leaf x1(a, b);` in `top`, is `parameter 'g' of instance 'x1' (module 'leaf') and variable 'x1__g' of block 'lb' of module 'leaf' both have the name 'x1__g' where the instances are flattened: rename the instance or that item of the module`: one error, at the name of the instance in the module whose instances are flattened. With more levels that is the instantiation of the first level in that module (`mid x1(a, b);` in `top`), and the message has the path of the instance from there (`instance 'x1.y'`, `'x1.y.z'`, and `'x[0]'` for one of an array of instances); a name that meets its item in the module between already (`real y__g;` in the block of `leaf`, with `leaf y(a, b);` in `mid`) is an error at that instantiation in `mid`, and each module of the file that has such an instantiation has the error. The inner scopes are a named block at any depth, the named block of a genvar loop, and an analog function with its variables, its arguments and its named blocks (`argument 'x1__g' of function 'f'`); the name of a block in a block or in a function is such a name itself (`block 'x1__g' of block 'lb'`).

- A named block is held against every item of its instance: a parameter, a `localparam`, a variable, an array and each of its elements (`` real \x1__arr[0] ; ``), a net, a bus, a branch, a function, a named block, an `aliasparam`, a genvar, and the net that is made for a port that is left open (`net of the open port 'q' of instance 'x1' (module 'leaf') and variable 'x1__open__q' of block 'lb' of module 'leaf' ...`). It is held against the items of the instances below it as well: `real x1__y__g;` in the block `lb` of `mid` beside `leaf y(a, b);` is `parameter 'g' of instance 'x1.y' (module 'leaf') and variable 'x1__y__g' of block 'lb' of module 'mid' ...`.
- An analog function sees the parameters and the functions of its module and nothing else of it, and a path into an instance is refused inside a function, in the file as it is written (`'y' was not found in the current scope`). Its names are held against the parameters, the array parameters with their elements and the functions of its own instance, and against nothing else.
- It is refused whether or not the scope uses the name or reads the item.
- Before, inside such a scope the item of the instance was the name of the scope, without a word: 707 S where the text says 702 S (`g` beside `real x1__g;`, in a block and in a function) and 7702 S for 2702 S (`y.g` read in that block of `mid`), with compiler `2e31f521` as well; and since the arrays have the names of their instances 727 S for 721 S (`` real \x1__arr[0] ; ``) and 8787 S for 8721 S (an array `x1__arr` of the block). A net, a bus, a branch, a function, a block, the net of an open port or the name of an array under such a name was an error at a line of the text that the compiler makes (`expected a function but found variable 'x1__fn'`), and a block in a block or an argument of a function that is spelled like such an element stopped the compiler (`invalid HIR: path BitSelect ... was not resolved`).
- What stays, with the values that the text says: the same module under another instance name; a block of an instance beside (`real x1__g;` in a block of `other x2`); a name of the level above (`real x2__g;` in a block of `mid`, with `leaf x2` beside `mid x1` in `top`; `real x1__h;` in a block of `leaf` for a parameter `h` of `mid`); a variable of a function with the name that a variable, an array variable or its element, a net, a branch or a named block of its module gets; a function of `mid` with the name that an item of its instance gets; an index outside of the range; and a name that the module of the instance has itself (`parameter real x1__g` of `leaf` and `real x1__g;` in its block): the two are written with one new name.
- A name of an inner scope that is spelled like a port of its module is the name of the scope inside of it, as in the module by itself; where the instance is written, the port is the net of the module above everywhere else. `real p;` in a block of `leafp(p, n)` that stands in a block with `real a;`, and `leafp x1(a, b);` in `top`: 37 S, as the text says and as `leafp` by itself. Before (compiler `a13644ed`) the port was the net wherever the word stood, also where an inner scope had declared that name for itself: 33 S, without a word. So for a variable, an `integer`, a parameter, a `localparam`, an array and a block as the name; in a block at any depth, in the named block of a genvar loop and in an analog function (a variable, an argument, a block of it); with the port at a net, at a bit of a bus, at the reference, at a net of the module between and left open, and with two ports at one net (37.5 S; 33.5 S before); for an array of a block with the name of a bus port; and with 2, 8 and 64 instances (74 S, 296 S, 2368 S), an array of instances, and two and three levels. In such a scope the port is reached by the name of its module (`leaf.p`: 137 S); a parameter of the block is read from the module above by its path (`x1.lb.in.p`: 337 S; 333 S before); and `$param_given(g)` under a parameter `g` of a block is that of the block (9 S; 19 S before, with that of the parameter `g` of the module, which the instantiation assigns). A path to such a name is that name wherever the module has the path: in a statement, in the first value of a variable, in the declaration of a parameter or of a `localparam` of the module (its default, its range, the pattern of an array) and in a value that an instantiation in the module assigns, behind the name of the module as well (`leaf.lb.c`), and behind `$root` and that name (`$root.leaf.lb.c`). `parameter real q = lb.c + 5.0;` in `leaf(p, n, c)`, whose block `lb` has the parameters `c` (4) and `k` (7), with `leaf x1(a, b, k);`: 409 S, as `leaf` by itself; before, `'k' was already declared in this scope` at a line of the text that the compiler makes. `keep = keep + $root.leaf.lb.c;` behind that block, which sets `keep` to 100 times its `c`: 404 S, as `leaf` by itself; before, the same message.
- A name of an inner scope that is spelled like a word which the text of the instance is written with gets a name that nothing else of the file has, wherever its scope uses it and wherever a path leads to it: the name of its instance in front and `__h0` behind (a variable `b` of a block of `x1` is `x1__b__h0`; `__h1`, `__h2` and so on in a file that has an identifier with `h0` in it). Such a word is the net of the module above at a port, in a scope that reads the port or contributes to it (`real n1;` and `I(p, n) <+ n1 * V(p, n);` in a block of `leaf`, with `leaf x1(n1, b);`: 37 S); the name of the module above, beside a path that starts with the name of the module (`real top;` and `leafh.g` in a block or in a function of `leafh`, instantiated in `top`: 702 S); the net that a path to a port of an instance leads to (`y.p` in a block of `mid` that declares `a`, with `mid x1(a, b);`: 35 S, and so in the module whose instances are flattened itself); and a bus of the module above or of an instance beside, which a block of a module cannot have as a name of its own (`'w' requires a bit-select [i]`, in a module without instances as well). Before, each was an error at a line of the text that the compiler makes (`type mismatch: expected net reference but found real variable reference`, `expected a scope but found variable 'top'`). A name that meets no such word in its scope keeps its name. A path to a name with a new name is written with it: `leaf #(.g(lb.a + 5.0)) x1(p, n, k);` in `mid(p, n)`, whose block `lb` has `parameter real a = 4.0;` and contributes to the port, with `mid y(a, b);` in `top`, is 409 S (before, `type mismatch: expected branch reference, net reference, net reference or port-flow reference but found real parameter ref` at a line of that text), and so with `$root.mid.lb.a` as the path. The new name meets no other name, whatever the file declares: `real x1__a;` in `top` beside `leaf x1(a, b);`, where a block `lb` of `leaf` has `real a;` and contributes to the port, is 38 S (37 S of the instance and 1 S of `x1__a`), and so with a parameter, an alias parameter, a net, a branch, a function, a block, a variable of a block, an instance or a module of that name, in front of the instance and behind it, in the module between, from a macro, with an array of instances and with 64 instances.
- A path into a block of an instance (`x1.lb.a`) is followed from its first name on, as in the module by itself: the names behind an instance are names of the module of that instance, whatever the module of the path has under those names itself (a block `lb` of its own with an `a` in it, a port, a parameter that the module above assigns). `real a; a = 2.0; I(p, n) <+ (a + x1.lb.a) * V(p, n);` in the block `lb` of `mid(p, n)`, where the block `lb` of `leaf` has `parameter real a = 4.0;`, with `leaf x1(p, n, k);` in `mid` and `mid y(a, b);` in `top`: 415 S (409 S of the instance, 2 and 4), as the module that is written out by hand; before, `type mismatch: expected branch reference, net reference, net reference or port-flow reference but found real variable reference` at a line of the text that the compiler makes. With `integer g; g = 2;` and `x1.lb.g` in that block, a parameter `g` of `mid` that `top` assigns (`mid #(.g(3.0)) y(a, b);`) and the parameters `g` (4) and `y__g` (7) in the block of `leaf`: 415 S, as with compiler `a13644ed`.
- Not done: a name of a block of the instance that is spelled like a bit of a bus of the instance (`` real \x1__bw[0] ; `` beside `electrical [0:1] bw;`) is an error at a line of the text that the compiler makes where the block uses that bit (`type mismatch: expected net reference but found real variable reference`); where it does not, the two are two things (37 S).
- Not done: a file with an instantiation that has every character there is (each scalar value from U+0001 to U+10FFFF, 4.4 MB in one comment) is refused, after half a second: `the file has every character: none is left to mark a path with`. Where the text of the instances is written, a path into an instance is marked with a character that the file does not have. Compiler `a13644ed` compiled that file; a file with every character of the basic plane compiles as before, in the same time (0.2 s).
- Not done either, and as with compiler `a13644ed`: behind `$root` and the name of the module, `$param_given` and `$port_connected` do not find what the name alone finds. `$param_given($root.leaf.g)` in `leaf` is 0 where the instantiation assigns `g`, without a message (`keep + g + 100.0 * $param_given($root.leaf.g)` with `leaf #(.g(3.0)) x1(a, b, k);`: 403 S; 503 S with `$param_given(leaf.g)` and with `$param_given(g)`). `$port_connected($root.leaf.c)` is an error at a line of the text that the compiler makes (`expected a port reference but no direction was declared for net 'k'`); `$port_connected(leaf.c)` compiles. In a module that has a block with the module's own name, a path that starts with `$root` and that name is such an error as well (`'x1__leaf' was not found in '$root'`). And an instance that is named like the module it stands in is not what a path with that name in front leads to: `mid.lb.q` in `mid(p, n)`, which has `leaf #(.g(3.0)) mid(p, n, k);` and a block `lb` of its own, is the `q` of the own block, without a message (453 S; 407 S with the `q` of the instance, as Verilog-AMS 2023, 6.2.1 has it: "The ambiguity is resolved by giving priority to the local scope").
- Two names of one module that both meet an item of the instance are reported one at a time: the second error comes when the first name is repaired.

Not supported by a path: an index that is a parameter or a variable (`x1.arr[k]`: `bus bit-select index must be a constant`), the array as a whole (`fsum(x1.arr)`: `'arr' was not found in 'x1'`) and an alias of the array (`x1.coef[1]`: `'coef[1]' was not found in 'x1'`). An index outside of the range is an error at its place: `'arr[2]' was not found in 'x1'`. The type of an element of a pattern is checked in the text that the compiler makes of the modules, and the error stands at a line of that text (`type mismatch: expected real value but found string literal` for `'{"a", 2.0}`). Not done: a pattern inside an expression (`#(.g((1.0 + ('{1.0, 2.0}))))`) and a name of the module that is spelled like a bit of a bus or like an element of a vector branch of an instance (`` electrical \x1__w[0] ; ``, `` branch (a, b) \x1__br[0] ; ``) are errors at a line of that text as well, and `` x1.\arr[1]  `` as a path is `path 'x1.arr[1]' leads to no item of an instance`, a message without a place.

Eight instances of a module with an array of 300 elements compile in the time and the memory of the module that is written out by hand (16.6 s and 20.4 s against 17.1 s and 19.5 s, 531 MB each; LLVM 21, the machine of the tests).

Tests: `instance_arrays_names`, `instance_arrays_sizes`, `instance_arrays_reading`, `instance_arrays_values`, `instance_arrays_paths`, `instance_arrays_names_above`, `instance_arrays_refused`, `instance_arrays_parentheses`, `instance_arrays_more` and `instance_arrays_controls` (each module against the one that is written out by hand, with `-s`, without and with `-O 0`: the parameters of the descriptor; with nothing given, with everything given and with the arrays given, the values, the given flags, the nodes, the residuals and the Jacobian at three points; and a conductance that is worked out by hand; before, 405 of the 480 checks of the first seven were red); the ui test `instance_array_param_errors.va` (27 errors, each on its line); and in `hir` `an_array_parameter_of_an_instance` (the text that the compiler makes of the modules), `array_parameter_assignment_errors_are_reported` and `the_name_of_an_array_parameter_of_an_instance` (each message, once, at its place). For a name of an inner scope of an instantiated module: `instance_arrays_inner_names` (39 files that are refused at the instantiation, each with its one message, its line and its column; two with a path in a function; eleven that compile with the value that is worked out by hand; before, the test stopped where the compiler did) and `the_name_of_an_item_of_an_inner_scope_of_an_instance` in `hir`. For a port and the names of the inner scopes: `instance_arrays_hidden_ports` (29 files, each as the module that is written out by hand and with the conductance that is worked out by hand), `instance_arrays_written_words` (23 such files), `instance_arrays_inner_names_more` (a bus, an alias parameter and a genvar as the item that a name of a block meets; a named block under `if`, `else`, `case` and an event; and the two errors of one file), and `the_names_of_the_inner_scopes_of_an_instance_and_its_ports` in `hir`; before, 157 of their 196 checks were red. And, each file as the module that is written out by hand and with the conductance that is worked out by hand: `instance_arrays_made_names` (25 files: an item that is spelled like such a name with the name of its instance in front, `x1__a`, of each kind and in each place that is named above, and one that is spelled like the new name), `instance_arrays_no_marks` (79 files: a character of any kind in a comment, a string, an attribute, an escaped name, the text of a macro and an include file leaves the modules as they are), `instance_arrays_alias_given` (18 files with `$param_given` of an alias), `instance_arrays_hidden_ports_more` (24 files: `$port_connected`, the flow of a port and a port branch beside and inside such a scope, a connection by name, the scope under `while`, `for` and in `analog initial`; and 2 that are refused in the file as it is written), `instance_arrays_names_in_every_place` (256 files: a name of a block as a word in its block and behind a path, to a block of the module and into a block of its instance, with `$root` in front and without, in the default and the range of a parameter, a `localparam`, the pattern of an array, a value of an instantiation, the first value of a variable, an attribute and a statement; with one to four levels, an array of instances and 2, 8 and 64 instances) and `instance_arrays_paths_into_blocks` (62 files: a path from the module above into a block of an instance and of the instance below it, beside a block of that module with the same names; a path in a default and in a value with the port open, at a bit of a bus and at a net that is spelled like a name of the block; a path into a block of an instance in a block of the same name; a path with `$root` in front of the name of the module in a statement, a default and a value, in the block and in one beside it, through a block in a block and the block of a genvar loop, with blanks, comments, escaped names and macros; and 2 that are refused at the instantiation).

A net that is declared ground
=============================

"Each ground declaration is associated with an already declared net of continuous discipline. The node associated with the net will be the global reference node in the circuit." (Verilog-AMS 2023, 3.6.4) "The potential of the reference node, which is called ground in electrical systems, is always zero (0)." (1.3.1.1)

```verilog
module top(a, b);
    inout a, b;
    electrical a, b, gnd, mid;
    ground gnd;
    analog begin
        I(a, gnd) <+ 1m * V(a, gnd);
        I(a, mid) <+ 2m * V(a, mid);
        I(mid, b) <+ 3m * V(mid, b);
        I(mid, gnd) <+ 4m * V(mid, gnd);
    end
endmodule
```

- The potential of such a net is zero wherever it is read, and its node is the reference node of the simulator. The descriptor has the node of the net and the reference node among its collapsible pairs, and the set-up of every instance marks the pair: this is the node collapsing of OSDI, as `V(x) <+ 0;` uses it. The simulator has no unknown for the net.
- This holds for a branch with a name and without one, in both directions, for a potential contribution (`V(mid, gnd) <+ 1k * I(mid, gnd);`), for a net that is shorted to the ground net (`V(mid, gnd) <+ 0;`), for several ground nets, for a ground net of another discipline (`thermal tg; ground tg;`) and for a ground net at the ports of instances.
- What flows from the reference node to itself is in no equation: `I(gnd) <+ x;` and a contribution to a branch between two ground nets are left out. Before, `I(gnd) <+ 1m;` was a panic of the compiler (`internal error: entered unreachable code`).
- A source of potential on a declared branch with the reference node at both ends is not left out (`branch (g) bg; ... V(bg) <+ 2k * I(bg) + 2m;` with the ground net `g`, a branch between two ground nets, a branch from a ground net to itself): no potential is across it, and its flow is the unknown of its equation, `0 = 2k * I(bg) + 2m`, as that of a branch from a net to itself is (`branch (a, a) br;`). It was left out with the rest, and `I(bg)` read 0. As before, a flow that is contributed to such a branch, a potential of zero on it and every contribution to the unnamed branch there (`V(g) <+ 2k * I(g) + 2m;`) are in no equation, and a probe of such a flow reads 0. Test: `tie_flow_reference_node` (5 modules against the module with the flow written out, three with such a source of potential and two with what is as before, and the pairs of 2 of them: the ground nets with the reference node, and none for a flow).

Before, the node of the net was an unknown of the model and a node of its own in the simulator (`n1#gnd` in ngspice). No potential is read from it, so its column of the matrix was empty. Measured with 14 models, a at 1 V and b at the reference (compiler `d6f6ad35`; the module above is one of them, and 2.5556 mA is its current):

- VACASK stopped on each of the 14: `NaN found in vector, row node 'nx:gnd'`, and the analysis was aborted.
- ngspice with KLU (`option klu`, as an init file for the Skywater PDK has it; the default of ngspice is Sparse 1.3) gave 0 V at every node, also at the 1 V source, and 0 A, without a message, for 8 of the 14 (the module above among them). It was right for the other 6.
- ngspice with Sparse (`option sparse`) was right for the 14. With a branch that has a name (`branch (a, gnd) br;`) it stopped too: `singular matrix: check node n1#gnd`.

Now each is right in the three.

A net that nothing is connected to. `electrical a, b, free, mid;` with no contribution to `free`, no branch at it and no place that reads its potential: the net is in no equation. Its row and its column of the matrix are empty, and no simulator can solve for it. What its potential is, nothing can tell, and nothing asks. Its node is collapsed into the reference node as that of a ground net is, and the simulator has no unknown for it. This holds for a net that only a statement that is never reached has (`if (0) I(free, b) <+ ...;`). A net whose potential is read and that nothing drives stays an unknown: what its potential is, is the simulator's to say. That holds wherever it is read: in a contribution, in a system task, in a variable of the operating point, in the expression of an event. A second name of a net, `V(alias, mid) <+ 0;` with nothing else at `alias`, is that net and not the reference node: it is left to the collapse of the two.

Before (compiler `d41263e4`, 8 models with such nets, a at 1 V): VACASK stopped on each (`NaN found in vector, row node 'nx:free'`). ngspice with KLU gave 0 V at every node without a message for four of them, was right for the one whose net is the last one of the module, and ended with a segmentation fault (exit status 139) for the three with 8, 64 and 300 such nets. ngspice with Sparse was right for the 8. Now each is right in the three.

Not done. A net whose only connection is a potential of zero that a parameter switches, `if (tie) V(alias, mid) <+ 0;` with nothing else at `alias`, is left alone: which instance has the tie is known at the set-up of the instance only. Where the parameter switches the tie off, nothing is connected to the net in that instance and it is an unknown with an empty row and column (measured with `tie = 0`: ngspice with KLU 0 V at every node without a message, ngspice with Sparse right, VACASK stops). The same tie under `if (0)` is removed, and the net is one that nothing is connected to.

A port that is declared ground. "Any net of continuous discipline can be declared to be ground. In this case, the node associated with the net shall be the global reference node in the circuit. This is compatible with all analog disciplines and can be used to bind a port of an instantiated module to the reference node." (1.3.1.1) A port is such a net, and what is connected to it is on the same node.

```verilog
module top(a, g);
    inout a, g;
    electrical a, g;
    ground g;
    analog I(a, g) <+ 1m * V(a, g);
endmodule
```

- The terminal and the reference node are a collapsible pair of the descriptor, and the set-up of every instance marks the pair: the tie that `V(g) <+ 0;` at a port is. The module has zero for the potential of the port, and no entry of the matrix in its column.
- A port of the module of an instance: `ground n;` in that module makes the net that the port is connected to the reference node, whether that is a port of the module that has the instance, a net of it or a bit of a bus, and through any number of levels. A port that is left open is the reference node as well. In the text that the modules are flattened to, the port is a ground net of the instance (`x1__n`) and the net is tied to it (`V(x1__n, b) <+ 0;`, with the access function of the discipline of the port).
- A ground net of the module of an instance (`electrical g0; ground g0;` in that module) is the reference node. Before, such a module could not be instantiated: the declaration lost its `ground` in the flattened text, and what was left was no declaration (`unexpected token ';'; expected identifier`, at a line of a file `...__elaborated.va` that the user does not have).
- A bus is declared ground with its range, as the syntax of the standard has it: `electrical [1:0] g; ground [1:0] g;`. `ground g;` for a bus declares a net `g` without a discipline, which is an error.
- How the tie at a terminal is carried out is the simulator's. VACASK takes the node of the circuit for its reference node. The ngspice fork (ver_55 with the events of OSDI 0.5) puts a branch of 0 V between the node and the reference node. ngspice 45.2 carries out no tie at a terminal, neither this one nor `V(g) <+ 0;`, and says nothing: the node of the circuit stays what the rest of the circuit makes it, and the module has zero for it all the same.

Before (compiler `5dca4e7b`), with a at 1 V and the port behind 1 kilohm from 2 V, in ngspice with KLU and with Sparse and in VACASK alike: the node at the port was at 2 V and its supply gave nothing, where 0 V and 2 mA are right; the module drew its 1 mA from a. Where the port is that of the module of an instance, its declaration was dropped and the module was a conductance between its two ports (1.5 V at the node, 0.5 mA through the module). Of 18 models one was right, the tie written out; 15 were another circuit, without a message; 2 did not compile. Now the 18 are right in the three, and so are a potential contribution to a branch at such a port, conductances of 1 nS and 100 S at two of them, a bus of 32 such terminals, and two instances at one node of which one is three devices in parallel. The release v24.0.2mob has the node at 2 V as well (it reads no instances).

Tests: `ground_nets` (nine modules with `-s` and without: the collapsible pair, its mark after the set-up, the nodes of the simulation, the current at every node, an entry of the matrix for every unknown) and `ground_unconnected` (eleven modules: four with nets that nothing is connected to, five with a net that is only read and stays an unknown, two with a second name of a net; no net but those of the first four is at the reference node). Checked in ngspice with KLU and with Sparse and in VACASK, with `-s` and without: 434 checks in `local-probes/ngspice-ver_55/ground-net` (31 models: 20 with ground nets, among them chains of 8, 64 and 300 nets with the ground net declared in the middle, 8 with nets that nothing is connected to, among them 8, 64 and 300 such nets around one that is used, and 3 with a second name of a net). For the ports: `ground_ports` (19 modules with `-s` and without: the pair of every net at the reference node and its mark after the set-up, the unknowns of the simulation, the current at every other node, no entry of the matrix in the column of such a terminal; before, 46 differences in 18 of the 19, two of which did not compile) and `a_ground_declaration_in_the_module_of_an_instance` in `openvaf/hir/src/elaborate.rs` (the declarations and ties of the flattened text). In ngspice with KLU and with Sparse and in VACASK: 176 checks in `local-probes/ngspice-ver_55/ground-port` (21 models and two instances at one node; what ngspice 45.2 and the release v24.0.2mob have is printed as notes). The 629 recorded libraries (517 and 112) have the same bytes as before.

The flows at a node from the branches to other nodes
=====================================================

The compiler looks for the nodes that are at zero in every large signal analysis, the nodes of a noise network: a node with a flow that is linear in its potential and, beside that, nothing that is not at zero itself.

```verilog
I(n) <+ V(n) - white_noise(4 * `P_K * $temperature / r, "thermal");
I(a, b) <+ gm * V(n);
```

What depends on the potential of such a node is kept out of the equations of the large signal analysis, and has no derivatives there.

The equation of a node has the flows of every branch at the node. Those of a branch from the node to another node were not looked at where the potential of that branch is read nowhere:

- a source of current, `I(a, q) <+ 1m;` or `I(a, q) <+ 1m * V(a, b);`, also on a named branch;
- a source of potential, `V(a, q) <+ 0.5;`, and a branch that is one or the other (`if (sw > 0) V(a, q) <+ 0.5; else I(a, q) <+ 1m;`);
- a potential of zero that makes two nets one, `V(q, s) <+ 0;`.

With `I(q) <+ 2.0 * V(q);` beside one of them the potential of `q` was taken for zero, and its conductance was in no equation of the large signal analysis: 1 mA into the node and nothing out of it. No instance is needed for it. The file is the same in upstream's branch `mb-experimental`.

Now such a flow is part of the equation of both nodes of its branch: a node is at zero only if that flow is at zero too. A node of a branch that is, or can be, a source of potential is not taken for one (the flow of that branch is an unknown). What is at zero stays at zero: a node with noise alone, also with a noise source on a branch to another node, or with a flow there that is at zero itself.

Before and now, measured with 16 models at a source of 1 V, each compiled with `-s` and without, in ngspice with KLU, in ngspice with Sparse and in VACASK (compiler `229a671a` before):

| The module has `I(q) <+ 2.0 * V(q);` and | Before | Now |
|---|---|---|
| `I(a, q) <+ 1m;` (also written `I(q, a) <+ -1m;`, on a named branch, as the branch that is a source of current or of potential, and for 8, 64 and 300 nodes) | no solution: "DC solution failed" in ngspice, "Homotopy failed" in VACASK | 0.5 mV at `q` |
| `I(a, q) <+ 1m * V(a, b);` | ngspice: 0.4989 V at `q`, with two warnings that gmin stepping failed; VACASK: no solution | 0.5 mV at `q` |
| `V(a, q) <+ 0.5;` (also as the branch that is a source of current or of potential) | 0 A through the source of potential in all three, without a message | 1 A |
| `I(s) <+ -1.0 * V(a, b); V(q, s) <+ 0;` (also with a third net) | no solution | 0.5 V at `q` |
| `I(s) <+ 1.0 * V(s) - 1m; I(s, q) <+ 1m * V(s);` | ngspice: 999.0 nV at `q`, without a message; VACASK right | 499.5 nV at `q` |

Before, 3 of the 16 were right in ngspice with KLU, 3 with Sparse and 4 in VACASK (a charge on such a branch, the flow at the node itself and a node with noise alone were right before too). Now the 16 are right in the three.

The 629 recorded libraries (517 and 112) have the same bytes as before: none of their modules has such a node, and none lost a node that is at zero.

Tests: `flow_from_another_node_is_not_small_signal` (ten modules; each failed before), `flow_at_zero_from_another_node_is_small_signal` and `constant_offset_at_an_inner_node_is_not_small_signal` in `openvaf/sim_back/src/topology/test.rs`, and `small_signal_flow_from_another_node` (nine modules with `-s` and without: the flow and the charge at every node). In the simulators: `local-probes/ngspice-ver_55/small-signal-node/run.py` (230 checks).

A product at a node of a noise network
=======================================

What depends on the potential of a node that is at zero in every large signal analysis (see the section before) is kept apart from the equations of the large signal analysis: the part of each contribution that is linear in that potential, which is all that a noise analysis and an AC analysis need of it. A product of two values that both depend on the potential is not linear in it:

```verilog
I(q) <+ V(q) / r + white_noise(pwr, "n");
I(a, b) <+ V(a, b) / ro + gm * V(q) * (1.0 + V(q));
```

The linear part was built without such a product. Two things followed, both in the compiler as pushed (`e343a35d`), and the code is the same in upstream's branch `mb-experimental`:

- a contribution that is nothing but such a product beside what does not depend on the node, as the one above or `I(a, b) <+ V(a, b) / ro + V(q) * V(q);`, stopped the compiler: `thread 'main' panicked at openvaf/sim_back/src/topology/small_signal_network.rs`, "no entry found for key";
- beside a flow that is linear in the potential, the product was left out with its derivative at zero: `gm * V(q) + V(q) * (1.0 + V(q))` with `gm = 1m` was in the matrix with 1 mS for 1.001 S. The noise at `a` was 1e-7 V/sqrt(Hz) where 1.001e-4 is right, in ngspice with KLU, in ngspice with Sparse and in VACASK, without a message.

Now a node with such a product is not split: what depends on its potential stays in the equations of the large signal analysis with all of its derivatives, as it does for a function of the potential (`exp(V(q))`). The node is still at zero there, because its own equation says so. A node whose own flow is the product (`I(q) <+ V(q) * V(q);`) is handled the same way.

Measured with the three models above (a product that is the whole contribution, a square, a product beside a linear flow), each with three resistances of the noise network, compiled with `-s` and without: before, two did not compile and the third had the wrong noise at each of 13 frequencies from 1 mHz to 1 GHz in the three simulators; now the potential at rest, the noise at the 13 frequencies and the end of a transient analysis are those of the circuit.

No recorded library has such a product: of the 629 (517 and 112), 621 have the same bytes with this change and the next one together, and the four models that the next one changes have, compiled without `-s`, the same bytes with this change alone as without it.

Tests: `product_of_two_values_of_a_node_at_zero` in `openvaf/sim_back/src/topology/test.rs` (six modules) and `small_signal_product_at_a_node_at_zero` (eight modules with `-s` and without: the flow and the charge at every node and every entry of the matrix with the node at zero; both stopped with the panic before). In the simulators: the models `product`, `square` and `beside` of `local-probes/ngspice-ver_55/noise-network/run.py`.

A capacitor in a noise network
==============================

A node that is at zero in every large signal analysis (see [The flows at a node from the branches to other nodes](#the-flows-at-a-node-from-the-branches-to-other-nodes)) can have a charge as well as a conductance: the noise of the network then depends on the frequency.

```verilog
I(q) <+ V(q) / r + ddt(c * V(q)) + white_noise(pwr, "n");
I(a, b) <+ V(a, b) / ro + gm * V(q);
```

The noise at `a` is `ro * gm * sqrt(pwr) / |1/r + j w c|`: flat up to the frequency 1 / (2 pi r c), and falling with the frequency above it.

What depends on the potential of such a node is kept apart from the equations of the large signal analysis, and the matrix has its derivatives. A charge that comes from `ddt` is a value that the compiler makes when it turns the operator into the reactive part of the contribution, and that value was not among the contributions that were looked at: the potential in it was replaced by zero and nothing was kept in its place. The matrix had the conductance of the network and not its capacitance. The code is the same in upstream's branch `mb-experimental`.

Before and now, measured with 13 models and 56 sets of their parameters (the capacitance and the resistance times 1000 and by 1000), each compiled with `-s` and without, at 13 frequencies from 1 mHz to 1 GHz, in ngspice with KLU, in ngspice with Sparse and in VACASK (compiler `a25125ae` before; the three simulators agree in every number):

| The noise network | Before | Now |
|---|---|---|
| `I(q) <+ V(q) / r + ddt(c * V(q)) + white_noise(pwr, "n");` with 1 kOhm and 1 nF (also in a statement of its own, as `c * ddt(V(q))`, and on named branches) | 1e-7 V/sqrt(Hz) at every frequency, at 1 GHz too | 1e-7 at low frequencies, 7.07e-8 at 159 kHz, 1.59e-11 at 1 GHz |
| the charge leaves the terminals, the form of the induced gate noise of PSP: `I(cap) <+ ddt(c * V(cap)); I(a, b) <+ -ddt(k * c * V(cap));` | no noise at all: 0 at every frequency | 3.14e-10 at 1 kHz, 5e-8 at 1 GHz |
| a charge of the branch to another node, `I(q, a) <+ ddt(c * V(q));` | 0 at every frequency | 1e-7 at 1 GHz |
| two nodes at zero with a charge of the one at the other, `ddt(c2 * V(s))` | 0 at every frequency | 1.99e-7 at 100 kHz |

Before, 18 of the 56 sets were right in each of the three simulators (the networks without a capacitor, a capacitor at a node that is not at zero, and a charge that is a product, which is not split). Now the 56 are, with the potentials at rest and the end of a transient analysis.

In a large signal analysis nothing changes: the node is at zero and its charge is zero. A capacitor between two inner nodes whose potential difference is read, `I(q, s) <+ ddt(c * V(q, s));`, is as it was: neither node is taken for one at zero.

**Real models.** Four models of `integration_tests` have such a network for their induced gate noise, and the charge of the network is what flows into the gate:

```verilog
// BSIM6, TNOIMOD = 1
I(NC) <+ ddt(`MFACTOR_USE*mig * Cox * Weff * NF * Leff * V(NC));
I(`IntrinsicGate,`IntrinsicSource) <+ ddt(`MFACTOR_USE*0.5 * ((1.0 + sigvds) * mig * Cox * Weff * NF * Leff * V(NC)));
// HiSIM2, HiSIM_HV and HiSIM_SOTB, COIGN = 1 and COTHRML = 1
I(n) <+ 1*V(n) ;
I(BRgpsp) <+ ddt(V(n)*sigrat_s) ;
```

Their recorded descriptors (`openvaf/test_data/osdi/bsim6.snap`, `hisim2.snap`, `hisimhv.snap`, `hisimsotb.snap`) changed with the fix: the entries of the matrix from the noise node to the gate, the drain and the source have a capacitance now, and the entry to the gate did not exist. The noise at the gate, with 1 V at the drain and 1 V behind 1 kOhm without noise at the gate (`w` = 1 um and `l` = 100 nm, 10 um and 10 um for HiSIM_HV, the other parameters as the models have them), compiled before the fix and with it; ngspice with KLU, ngspice with Sparse and VACASK agree in the digits shown:

| Model | at 1 MHz before, V/sqrt(Hz) | with the fix | at 1 GHz before | with the fix |
|---|---|---|---|---|
| BSIM6, `TNOIMOD=1` | 3.212e-17 | 9.326e-15 | 3.211e-14 | 9.326e-12 |
| HiSIM2, `COIGN=1 COTHRML=1` | 0 | 1.263e-14 | 0 | 1.263e-11 |
| HiSIM_HV, the same | 2.844e-24 | 9.409e-12 | 1.29e-21 | 4.184e-09 |
| HiSIM_SOTB, the same | 0 | 1.119e-14 | 0 | 1.119e-11 |

Before, these models had no induced gate noise when compiled with this compiler: the HiSIM models had no noise at the gate at all, and BSIM6 with `TNOIMOD=1` had at the gate what it has with `TNOIMOD=0`, 290 times less. For comparison, the HiSIM2 that ngspice has in C (level 68, its version 2.80 where the Verilog-A source is 3.1.1) has 1.321e-14 at 1 MHz and 1.321e-11 at 1 GHz with `coign=1 cothrml=1` at the same sizes and bias: the same rise with the frequency, and within 5 % of the fixed model. The values of HiSIM2 and HiSIM_HV with the fix are those of a compiler that has the rule of the simplifier for a sum times a factor corrected as well (see [Rules of the simplifier that changed a value](#rules-of-the-simplifier-that-changed-a-value)). This table had 4.791e-14 and 4.791e-11 for HiSIM2 and 9.406e-12 and 4.268e-09 for HiSIM_HV at first: the noise of the two models with the drain current and the capacitances that that rule gave them. With the selectors as the models have them by default (`TNOIMOD = 0`, `COIGN = 0`, `COTHRML = 0`) the four have the same noise at the gate before the fix and with it.

Of the 629 recorded libraries (517 and 112), 621 have the same bytes as before. The 8 that changed are these four models, each with `-s` and without.

Tests: `charge_at_a_node_at_zero` in `openvaf/sim_back/src/dae/tests.rs` (eight modules: the entries of the matrix that have a capacitance; seven failed before), `small_signal_charge_at_a_node_at_zero` (twelve modules with `-s` and without: the flow and the charge at every node and every entry of the matrix), and the snapshot `psp103` of `openvaf/test_data/contributions`, whose three charges are now kept. The defect was found by `networks_linear`: 240 random networks of conductances, capacitances and sources of current and of potential on up to six nets, each compared with the solution and the matrix that the test computes itself. In the simulators: `local-probes/ngspice-ver_55/noise-network/run.py` (1086 checks, among them the four real models: the noise at the gate at 1 MHz, its rise with the frequency, and the three simulators against each other).

A net that is tied to the reference node and to another net
===========================================================

`V(n1) <+ 0;` makes the net `n1` the reference node, and `V(n1, n2) <+ 0;` makes `n1` and `n2` one node. The compiler describes each as a pair of nodes that the simulator collapses (`collapsible` in the descriptor), and the set-up of an instance says which pairs are collapsed in it.

```verilog
V(n1) <+ 0;
V(n1, n2) <+ 0;
I(a, n2) <+ 1m * V(a, n2);
```

The pairs were written in the order of the statements: `(n1, gnd)`, `(n1, n2)`. ngspice collapses the pairs one after the other in the order of the list (`collapse_nodes` in `src/osdi/osdisetup.c`, the same in stock ngspice), and when the second pair comes, `n1` is the reference node already, which that code takes for a node like the others: `n1` gets the node of `n2` again, and neither is at the reference node. The count of the nodes is one too low after that, and the last node of the instance is read from beyond the list of its nodes. There is no message. With the two statements the other way round the result is right.

Now the pair of a net with the reference node is written behind the pairs of two nets where the net is tied to another net, so that the nets are one node when that node is made the reference node. That holds in whatever order the statements are, and whichever of them a parameter switches off. `V(n1, n2) <+ 0;` and `V(n2, n1) <+ 0;` are one pair. The pair of a net that is tied to no other net stays where its statement is (the thermal node of a transistor model, `V(t) <+ 0;`): the list of a module without such a net is as it was.

Before and now, measured with 1 mS from `a` (at 1 V) to each of `n1`, `n2` and `n3`, and 1 mS from `n3` to the reference node, 20 sets of ties and parameters, each compiled with `-s` and without (compiler `d3fe3b21` before, ngspice `f26d7b3c`):

| The ties | Before | Now |
|---|---|---|
| `V(n1) <+ 0; V(n1, n2) <+ 0;` (also with `V(n2, n1)`, with `V(n2) <+ 0;` in front, with a net that is declared ground, and with either tie under a parameter that is on) | ngspice with KLU and with Sparse: 1.001 mA, `n1` at 1 V, no message; 2.501 mA is right, and VACASK has it | 2.501 mA in the three |
| `V(b1) <+ 0; V(b2) <+ 0;` with `branch (n1, n2) b1; branch (n2, n1) b2;` | two pairs, `(n1, n2)` and `(n2, n1)`; ngspice with KLU and with Sparse: 0.751 mA, `n1` at 0.75 V, no message; 0.501 mA is right, and VACASK has it | one pair; 0.501 mA in the three |
| the same ties with the tie of the two nets first, a chain of ties with the reference node at an end or inside, a tie without the reference node, a tie to a terminal, `V(n1, n2) <+ 0; V(n2, n1) <+ 0;` | right | right |

Before, ngspice was right for 13 of the 20 sets, with KLU and with Sparse alike, and VACASK for all. Now the 20 are right in the three.

Of the models of `integration_tests`, BSIMSOI has such nets. It ties its body nodes `b` and `p` to the reference node (`V(b) <+ 0;`, `V(p) <+ 0;`) and to each other and to inner nodes (`V(b, p) <+ 0; V(b, db) <+ 0; V(b, sb) <+ 0; V(b, si) <+ 0;`). Its pairs `(b, gnd)` and `(p, gnd)` were the first two of its list and are the last two, so its library has other bytes (of the 629 recorded libraries these 2, BSIMSOI compiled with `-s` and without; the other 627 have the same bytes). Its results are the same: with 384 sets of its selectors (4 to 7 connected terminals, `SOIMOD` 0 to 3, `SHMOD` with `RTH0`, `TNODEOUT`, `RBODYMOD`, `RBODY`), each compiled with `-s` and without, the operating point with all its digits and the messages are the same before and now in ngspice with KLU and with Sparse (a result for the 384) and in VACASK (a result for 244; for the others it stops with the same message before and now: no convergence, or a singular matrix at the thermal node). The model has each of these ties to the reference node under `$port_connected` of that port, and ngspice does not carry out a tie at a connected terminal (see below), which is why the old order did no harm there.

Not the compiler's to cure, and reported to the ngspice session, which has it as its next job: a pair that says what the pairs before it say already. Three ties in a ring, a tie between two nets that are both the reference node, or a second pair with the reference node give 3.001 mA in ngspice where 0.751 mA and 2.501 mA are right: of 5 such sets ngspice is right for 2, before and now, and VACASK for the 5. Which ties are on is known at the set-up of the instance only (`if (p) V(n1, n2) <+ 0;`), so no order of the list can help there: the simulator has to skip such a pair. The same holds for a tie that joins two terminals, or a terminal and the reference node (`V(a, b) <+ 0;` with two ports): VACASK makes the two circuit nodes one, ngspice drops the tie without a message and the module is an open circuit there. A compiler that wrote a source of 0 V for every tie at a port would add an unknown to every transistor whose thermal port is tied to the reference node, so this is left to the simulator as well.

Tests: `ground_ties` (19 sets with `-s` and without: the order of the pairs, that no two pairs have the same two nets, the unknowns of the simulation and the flows; before, 13 of the sets had a difference: the pair with the reference node in front of a tie in 12, of which 7 stopped the set-up in the simulator of the tests, and two pairs with the same nets in 1), and `networks_linear` with `NETWORK_SEEDS=80` (3200 networks), which found it: three of its networks stopped the set-up. In the simulators: `local-probes/ngspice-ver_55/collapse-order/run.py` (180 checks, and 12 notes for what is ngspice's to skip; 28 of the checks failed before).

An operator in the argument of ddt, and the noise of a source with an unknown of its own
========================================================================================

A `ddt` or a noise source whose value reaches a contribution through sums and through factors that do not depend on the solution needs no unknown: the argument of the `ddt` is the charge of the branch, and the noise source is a source across the branch. With any other use the operator gets an unknown and an equation of its own (the nodes `implicit_equation_0` and so on of the module): a `ddt` inside another `ddt`, a noise source that is multiplied by a value of the solution, that more than one branch reads, or that is in the argument of a `ddt` or of an `idt`.

Two things were wrong there. The release v24.0.2mob gives the same for both.

**The argument of a `ddt` that is nothing but the value of another operator**

```verilog
I(a, b) <+ ddt(ddt(V(a, b)));
x = ddt(c * V(a, b)); I(a, b) <+ ddt(x) + x;
V(a, b) <+ ddt(ddt(c * I(a, b)));
I(a, b) <+ ddt(white_noise(pwr, "n"));
```

The compiler stopped: `attempted to read undefined value` in a release, `assertion failed: init.func.validate()` in a build with assertions. The charge of the branch was written down as the value of the inner operator before that operator got its unknown, and was not the unknown afterwards. With a factor between the two (`ddt(c * ddt(V(a, b)))`) or outside (`c * ddt(ddt(V(a, b)))`) the module was right; the others are the same module now.

**The noise of a source with an unknown of its own**

```verilog
I(a, b) <+ V(a, b) * white_noise(pwr, "n");
I(a, b) <+ 1m * V(a, b) + sqrt(abs(1m * V(a, b))) * white_noise(pwr, "shot");
x = white_noise(pwr, "n"); I(a, b) <+ x; I(a, q) <+ x;
I(a, b) <+ ddt(1n * white_noise(pwr, "m"));
V(out) <+ idt(V(in) + white_noise(pwr, "src"), 0.0);
```

Each of these compiled and had no noise, without a message: the module had the unknown and its row, and no noise source for it. A source whose power is its argument (`white_noise(pwr * V(a, b) * V(a, b), "n")`) or that has a constant factor was right, and is as it was. Now the unknown has its source. With the multiplier `m` the noise of a flow that reads the unknown has m times the power of that of one device, as that of any noise source.

Measured behind a resistor of 1 kilohm without noise, 1 V at the supply, in ngspice with KLU, ngspice with Sparse and VACASK (the three agree in every digit shown):

| The module | Before (`090cb666`, and the release v24.0.2mob) | Now |
|---|---|---|
| `I(a, b) <+ V(a, b) * white_noise(1e-16, "n");` | 0 V/sqrt(Hz) | 1.000000e-05 V/sqrt(Hz) |
| `x = white_noise(1e-16, "n"); I(a, b) <+ x; I(a, q) <+ x; I(q, b) <+ V(q, b);` | 0 | 2.000000e-05 |
| `I(a, b) <+ ddt(1n * white_noise(1e-16, "m"));` at 1 GHz | 0 | 6.283185e-05 |
| `I(a, b) <+ ddt(white_noise(1e-34, "m"));` at 1 GHz | the compiler stops | 6.283185e-05 |
| `V(out) <+ idt(V(in) + white_noise(4e-12, "src"), 0.25);`, the noise at `out` at 1 Hz, ngspice with KLU and with Sparse | 0 | 3.183099e-07, which is 2e-6 / (2 pi f) |

VACASK holds an `idt` that has an initial condition at that value in a small-signal analysis: `I(a, b) <+ idt(V(a, b), 0.0);` has no flow at any frequency of its AC analysis, where ngspice has 1/s. The noise through an `idt` is not the same there for that reason. It is so with any compiler, and is not looked into here.

No model of `integration_tests` has such a statement: their recorded descriptors are as they were. Of the 629 recorded libraries 4 have other bytes: two models of earlier probes, each compiled with `-s` and without, the one with the `idt` above and one with `x = x + white_noise(1.0, "w");` and `I(a, b) <+ x * V(a, b);`. Both had a noise of zero.

Tests: `ddt_of_an_operator` (31 modules, 43 with those of [Noise models made by a generator](#noise-models-made-by-a-generator); with `-s` and without, with the multiplier 1 and 4: the flow for 1 V at three frequencies and the density of the noise of that flow, from the matrix and the noise sources of the compiled module; before, 15 of the modules stopped the compiler and 10 had no noise source) and `operator_with_an_unknown` in `sim_back`. In the simulators: `local-probes/ngspice-ver_55/operator-unknown/run.py`, 23 modules: the flow at ten frequencies from 1 Hz to 1 GHz with the factor over twelve orders of magnitude, the flow in a transient analysis at 1 kHz and 1 MHz, and the noise at thirteen frequencies from 1 mHz to 1 GHz for 54 sets of power, supply, resistor and multiplier: 54494 checks. Before, of the 22 modules without the one with `idt`, 11 did not compile and 7 had a noise of zero. The transient analysis there uses Gear's method: the trapezoidal method does not hold the derivative of a derivative, whatever compiled it (ngspice has 2.1e5 A where 8.8e4 A is right after 1.9 periods of 1 MHz for `c * ddt(ddt(V(a, b)))`, which was compiled right before).

Noise models made by a generator
================================

The test `noise_generated` makes modules out of the ways of writing noise that the compiler takes, and compares each compiled module with what its statements say. A module has the terminals a and b, up to three nets of its own, and statements drawn from: conductances, charges, controlled and constant flows; branches with a potential (`V(x, y) <+ r * I(x, y) + ...`); flows that are noise; variables that hold noise; and a net that carries nothing but noise, with flows that its potential controls. A value of noise is written with calls of `white_noise` and `flicker_noise`, factors (numbers, parameters, potentials, flows, the temperature), sums and differences, `ddt` and `idt`, functions with the value zero at zero, products of two such values, and variables. A statement may stand under a condition of a parameter or of the operating point.

What is compared is what the module is to a circuit: the flows into a and b for a volt at a and at b, the densities of the noise of those flows and the density between the two, and the part of each that the sources of one name make, at three frequencies, with `-s` and without, for one device and for three in parallel. The test takes six seeds of 40 modules; `NOISE_SEEDS=n` takes n seeds.

Sixty seeds (2400 modules) found four things in the back end, and one in the simplifier (see [Rules of the simplifier that changed a value](#rules-of-the-simplifier-that-changed-a-value)). What the release v24.0.2mob does is said with each.

**An instruction that was added after the analysis**

The compiler works out once which instructions depend on the operating point, and keeps the answer as a set of bits. An operator that gets an unknown of its own then gets new instructions (a copy of the operations between it and the branches), and where another operator stands in its argument, a noise source in a `ddt`, the set is asked about those as well:

```verilog
x0 = -ddt(k1 * white_noise(4e-18 * abs(V(b)), "f"));
I(n1) <+ white_noise(pw, "shot") - (x0 / k1) * 1000.0;
```

They lie behind the end of the set. Where such an instruction was behind the last word of the set, the compiler stopped: `index out of bounds: the len is 1 but the index is 1` (`lib/bitset`), and the release v24.0.2mob "OpenVAF encountered a problem and has crashed!". That is a module of 64 instructions at that point, or of a multiple of 64: one size in 64. In a module of another size the set was read where nothing had been written, and the answer was "does not depend on the operating point"; no module was found in which that answer changed what was compiled. Now the answer for an instruction that was added is worked out from its arguments.

**An operator in the argument of `idt`**

```verilog
I(a, b) <+ idt(idt(V(a, b), 0.0), 0.0);
I(a, b) <+ idt(2.0 * idt(V(a, b), 0.0), 0.0);
I(a, b) <+ idt(V(a, b), idt(V(a, b), 0.0));
```

The argument and the initial condition of an `idt` were evaluated where the analysis integrates, and not in the analysis of the operating point, where the `idt` has its initial condition. An operator in them has an unknown and an equation of its own, and that equation was not there at the operating point: nothing in its row. "It is important to ensure that all analog operators are evaluated every iteration of a simulation to ensure that the internal state is maintained." (Verilog-AMS 2023, 4.5.15). The flag that takes the unknown of the inner operator away depended on the analysis as well, so a statement that a parameter switches off, `if (sw < 0.5) I(a, b) <+ idt(idt(V(a, b), 0.0), 0.0);`, left the unknown in the matrix. With a variable between the two (`x = idt(V(a, b), 0.0);` and `idt(x, 0.0)`) the module was right.

Beside `I(a, b) <+ 1e-3 * V(a, b);`, with 1 V across the module, in ngspice (the fork, with KLU and with Sparse):

| The statement | The release v24.0.2mob | Now |
|---|---|---|
| `I(a, b) <+ idt(idt(V(a, b), 0.0), 0.0);` | "Warning: singular matrix: check node n1#implicit_equation_1" and, with KLU, "The operating point could not be simulated successfully." | 1.0 mA at the operating point, without a warning |
| `I(a, b) <+ idt(2.0 * idt(V(a, b), 0.0), 0.0);` | the same | 1.0 mA |
| `I(a, b) <+ idt(V(a, b) + idt(V(a, b), 0.0), 0.0);` | the same; with Sparse an operating point with 1.01 mA | 1.0 mA |
| `I(a, b) <+ idt(V(a, b), idt(V(a, b), 0.0));` | the warning; "doAnalyses: matrix is singular" in the AC analysis, and no transient analysis | 1.0 mA; 1.001 A after 1 s |
| `if (sw < 0.5) I(a, b) <+ idt(idt(V(a, b), 0.0), 0.0);` with `sw = 1` | as the first row | 1.0 mA, without a warning |

Now the flow of the first three at 1 Hz and after 1 s of a transient analysis is that of `1e-3 + 1 / s^2`, `1e-3 + 2 / s^2` and `1e-3 + 1 / s + 1 / s^2`: 0.501, 1.001 and 1.501 A after 1 s. With `-s` and without, with KLU and with Sparse. The compiler of this fork had the same as the release v24.0.2mob before the change: six of the 43 modules of `ddt_of_an_operator` had a matrix without an inverse at the operating point, or an unknown that a parameter had switched off.

A delay or a filter in the argument had the same. `V(out) <+ idt(absdelay(V(in), 50n), 0.25);` and `V(out) <+ idt(laplace_nd(V(in), '{1.0}, '{1.0, 20n}), 0.25);`, with `1e6 + 0.5e6 * sin(2 pi 1e6 t)` V at the input, had no operating point; ngspice with Sparse went on from what its recovery left and had 14.0053 and 13.9587 V after 3.6 us. Now the operating point is 0.25 V and the result after 3.6 us is 4.00526 and 3.99874 V, the integral worked out by hand, in ngspice with KLU and with Sparse and in VACASK, with `-s` and without. `idt(idt(V(in), 0.5), 0.25)` with a sine of 1 V has 0.25 V and, after 3.6 us, 0.2500018 V in the same five.

**The cache of the set-up**

Values that do not depend on the operating point are worked out once, in the set-up of the instance, and kept. One of them is of another kind: the flag that takes the unknown of an operator away, a byte. Which of the kept values are flags was asked of a set that held the flags by their numbers in the set-up function, about values of the function that is evaluated, where a number means another value. A real value whose number was that of a flag got a slot of a byte:

```verilog
x0 = white_noise(3.2e-19 * abs($temperature)) / 1000.0;
if (sw < 0.5) I(b, a) <+ idt(-x0, 0.0);
```

(with seven more statements: one of the generator's modules; three of the 2400 of sixty seeds have it). A build of the compiler with assertions stops there: LLVM does not take the code ("Trunc only operates on integer", "Both operands to a binary operator are not of the same type!"). The release v24.0.2mob has no such check and writes the library, in which the power of that noise source is zero. The density of the noise at a, behind 1 kilohm, with `sw = 0`, in ngspice (KLU and Sparse the same, and ngspice 45.2 for the library of the release v24.0.2mob):

| Frequency | The release v24.0.2mob | Now | The statements say |
|---|---|---|---|
| 1 mHz | 9.985218e-10 V/sqrt(Hz) | 2.539190e-09 | 2.539190e-09 |
| 10 mHz | 1.000361e-10 | 2.539913e-10 | 2.539913e-10 |
| 0.1 Hz | 1.169769e-11 | 2.611283e-11 | 2.611283e-11 |
| 1 Hz | 6.175118e-12 | 6.601706e-12 | 6.601705e-12 |
| 1 kHz | 6.093855e-12 | 6.093856e-12 | 6.093856e-12 |

The values of the library of the release v24.0.2mob are those of the module without the source, to every digit shown.

**A `ddt` that nothing reads**

```verilog
x = 3.0 * ddt(V(a, b));
I(a, b) <+ V(a, b) + sin(x - x);
```

`x - x` is zero, and the product `3.0 * ddt(V(a, b))` is left over without a use. A `ddt` whose value no instruction reads is removed early; one that is read by an instruction that nothing reads got as far as the question which branches it reaches, and the compiler stopped: "ddt should have been deadcode eliminated" (the release v24.0.2mob: "OpenVAF encountered a problem and has crashed!"). The same with `0.0 * x`, and with a noise source in the `ddt`. With `x = ddt(V(a, b));` and `x - x` the module compiled. Now such an operator is one that is not evaluated.

No model of `integration_tests` is compiled to other code by the four changes of this section (the four models that change do so by the rules of the simplifier). Of the 578 recorded libraries of the probes 8 have other bytes: four sources of the probes of `idt` with a reset, each compiled with `-s` and without, which have `idt(idt(...))`, `idt(ddt(...))`, `idt(absdelay(...))` or `idt(laplace_nd(...))` in them.

Tests: `noise_generated` in `openvaf/openvaf/tests/noise/mod.rs` (240 modules of six seeds; with `NOISE_SEEDS=60` 2400 modules, of which 43 failed before the changes of this section and the rule of the simplifier, 39 with other values and 4 that stopped the compiler; all pass now). The matrix of a generated module is checked for an inverse before its values are used. `ddt_of_any_size` (the module that the generator found for the first of the four, with 0 to 32 further statements and with one more or not: 66 sizes, with `-s` and without: the compiler stopped at 3 of them). 12 more modules in `ddt_of_an_operator` (43 now; 9 of them failed, six for the `idt` and three for the `ddt` that nothing reads). `instruction_behind_the_end_of_the_set` in `sim_back/src/util.rs`. In the simulators: `local-probes/ngspice-ver_55/noise-generated/run.py`, the 206 of the 240 modules whose noise does not hang on a value that is exactly zero at the operating point (a simulator has what its solver leaves of such a zero: 1.4e-17 V with Sparse where KLU and VACASK have 0 V, which two derivatives made 19.7 V/sqrt(Hz) at 1 GHz of 0.99), each compiled with `-s` and without, in four circuits, in ngspice with KLU, with Sparse and in VACASK: the potential at the operating point, the AC response and the noise at 1 kHz, 1 MHz and 1 GHz, 22808 checks. The probes of `idt` with a reset that have an operator inside an `idt` (`idt-reset/limits`, `idt-reset/review`, `idt-reset/review2`) were run again with no failure.

Rules of the simplifier that changed a value
============================================

The compiler replaces an expression by a shorter one where a rule says that the two have the same value. The rules are used by the propagation of constants, by the combination of instructions and by the numbering of values, on the expressions of the model and on the derivatives that the compiler makes of them. Five of the rules were wrong. The release v24.0.2mob gives the values of the column "before" below.

**A sum times a factor**

`(a + b) * c` is `a * c + b * c`, and the rule takes that form where it needs no new operation: where `a * c` and `b * c` both have a shorter form, and their sum has one too. It took the product of the two for their sum. The flow of a module with 1 V across it (9 V in the row with `sqrt`), in ngspice:

| The flow | Before, and the release v24.0.2mob | Now |
|---|---|---|
| `(2.0 + 2.0 * V(a, b)) * 0.5` | 1.0 A | 2.0 A |
| `0.5 * (2.0 + 2.0 * V(a, b))` | 1.0 | 2.0 |
| `(2.0 * V(a, b) + 2.0) * 0.5` | 1.0 | 2.0 |
| `x0 = 2.0 * V(a, b); x1 = x0 + 2.0;` and the flow `x1 * 0.5` | 1.0 | 2.0 |
| `(0.25 + V(a, b) / 4.0) * 4.0` | 1.0 | 2.0 |
| `2.0 * (0.5 + 0.5 * tanh(V(a, b)))` | 0.7615942 | 1.761594 |
| `(2.0 * sqrt(V(a, b)) + 2.0 * sqrt(V(a, b))) * 0.5` | 9.0 | 6.0 |
| `(4.0 + 2.0 * V(a, b)) * 0.5` | 3.0 | 3.0 |

The last row was right: the product of `2.0` and `V(a, b)` is no value that the module has already, and the rule left the expression alone. In the others the product of the two parts is `1.0 * V(a, b)`, or `tanh(V(a, b))`, or `sqrt(V(a, b)) * sqrt(V(a, b))`, which is a value that is there.

The derivatives go through the same rule. `I(a, b) <+ 0.5 * (2.0 * exp(V(a, b)) + V(c, b)) * 1e-3;` has the derivative `0.5 * (2.0 * exp(V(a, b)) + 0.0) * 1e-3` by `V(a, b)`, and that was `exp(V(a, b)) * 0.0`: no slope. Behind 1 kilohm from 2 V, with c at 0.5 V, ngspice found no operating point ("Dynamic gmin stepping failed", "True gmin stepping failed", "source stepping failed"; the fork with KLU and with Sparse, and ngspice 45.2). The same module written `(exp(V(a, b)) + 0.5 * V(c, b)) * 1e-3` was right. Now both have `v(a) = 0.3420996` and 0.4152996 V at a for 1 V of the supply, which is the solution of `v + exp(v) = 1.75` and `1 / (1 + exp(v))`.

The noise goes through it as well: what a noise source puts into a branch is the derivative of the branch by the source. The density of the noise of the potential at a, with the module alone on a current source of 0 A, at 1 kHz:

| The contribution | Before, and the release v24.0.2mob | Now |
|---|---|---|
| `V(a, b) <+ 2.0 * I(a, b) + 0.5 * (sinh(2.0 * white_noise(4e-18, "shot")) + white_noise(1e-18, "thermal"));` | 5.0e-10 V/sqrt(Hz) | 2.061553e-09 V/sqrt(Hz) |
| the same with `3.0 * white_noise(1e-18, "thermal")` | 1.5e-09 | 2.5e-09 |
| the same with `V(a, b)` in the place of the second source | 0 | 4.0e-09 |
| `I(a, b) <+ 0.5 * V(a, b) + 0.5 * (sinh(2.0 * white_noise(4e-18, "shot")) + white_noise(1e-18, "thermal"));` | 1.0e-09 | 4.123106e-09 |
| the same with `ddt(1e-9 * V(a, b))` in the place of the second source | 0 | 4.0e-09 |

The values of the last column are those of the sources: `sinh(2.0 * n)` has the slope 2 at zero, so the first row is `0.5 * sqrt(4 * 4e-18 + 1e-18)`, and the fourth is that over 0.5 S.

**The root of a square**

`sqrt(x * x)` and `sqrt(pow(x, 2.0))` were `x`. The standard has `sqrt(x)` as the C function `sqrt(x)`, "Square root" (Verilog-AMS 2023, Table 4-14): the root that is not negative. With -1 V across the module (-2 V in the last two rows):

| The flow | Before, and the release v24.0.2mob | Now |
|---|---|---|
| `sqrt(V(a, b) * V(a, b))` | -1.0 A | 1.0 A |
| `sqrt(pow(V(a, b), 2.0))` | -1.0 | 1.0 |
| `sqrt(V(a, b) ** 2)` | -2.0 | 2.0 |
| `x0 = V(a, b) * V(a, b);` and the flow `sqrt(x0)` | -2.0 | 2.0 |

`sqrt(x) * sqrt(x)` is `x` as before: the root is there for `x` that is not negative only (Table 4-14, the domain of `sqrt`: "x>= 0").

**An inverse function of its function**

`asin(sin(x))`, `acos(cos(x))`, `atan(tan(x))` and `acosh(cosh(x))` were `x`. `sin`, `cos` and `cosh` are there for "All x" (Table 4-15), and their inverse functions, the C functions of the same names, give back one value of the many that have that sine: `asin(sin(3.0))` is 0.1415927, which is pi - 3.

| The flow | At | Before, and the release v24.0.2mob | Now |
|---|---|---|---|
| `asin(sin(V(a, b)))` | 3 V | 3.0 A | 0.1415927 A |
| `acos(cos(V(a, b)))` | -1 V | -1.0 | 1.0 |
| `atan(tan(V(a, b)))` | 3 V | 3.0 | -0.1415927 |
| `acosh(cosh(V(a, b)))` | -1 V | -1.0 | 1.0 |

The other pairs are `x` as before, because they are `x` wherever both functions are there: `sin(asin(x))`, `cos(acos(x))`, `tan(atan(x))`, `sinh(asinh(x))`, `asinh(sinh(x))`, `cosh(acosh(x))`, `tanh(atanh(x))`, `atanh(tanh(x))`, `exp(ln(x))` and `ln(exp(x))`. They differ from the functions outside the domains of Table 4-14 and Table 4-15 only (`exp(ln(x))` is -1 at -1 V, where "Input values outside of the valid range for the operator shall report an error", 4.3.2), and where a function leaves the range of a real number (`ln(exp(x))` is 800 at 800 V).

**Two rules that changed nothing in a model**

"A op (B op C)" is looked at as "B op (C op A)" where "C op A" has a shorter form. Where that form is `C`, the result is "B op C", the right side of the expression; the left side, `A`, was returned. No model was found that reaches it: the unit test of the rule does. And `(X * Y) / Y` is `X`: the rule compared `Y` with the left side of the division, which it never is. It fires now.

**Found and not changed**

`pow(0.0, p)` is 0 for any exponent. With `p = 0` a base that is zero at run time gives 1 (the C function): `pow(0.0, p) + V(a, b)` is 1.0 at 1 V and `pow(x0, p) + V(a, b)` with `x0` zero at run time is 2.0. The domain of the standard is "if x = 0, y > 0" (Table 4-14), so the two differ outside of it only, and without the rule the derivative by the exponent is `0 * ln(0)`.

**In the models of `integration_tests`**

Of the 26 models, each compiled with `-s` and without, four are compiled to other code: BSIM4, HICUM L2, HiSIM2 and HiSIM_HV. The libraries of the other 22 have the bytes that they had. Which rule changes which was found by compiling each with one rule as it was and the others as they are: the root of a square for BSIM4, the sum times a factor for HICUM L2 and HiSIM2, both for HiSIM_HV. The other three rules change none of the recorded libraries. Each of the four was then run in ngspice three ways: with the rule as it was (the library of the release v24.0.2mob has the same values where it was run: HiSIM2), with the rule as it is, and with the rule taken out altogether, which rewrites nothing.

*HiSIM2* (3.1.1; `w=1e-6 l=1e-7`, `coign=1 cothrml=1` and the defaults): the drain current had another value at every one of 20 operating points, and the AC response and the noise with it.

| Drain, gate | The rule as it was, and the release v24.0.2mob | Now, and with the rule taken out | The HiSIM2 that ngspice has built in (2.8.0) |
|---|---|---|---|
| 0.05 V, 0 V | 2.185e-09 A | 1.177e-10 A | 1.581e-10 A |
| 0.05 V, 0.4 V | 5.415e-05 | 6.264e-06 | 9.041e-06 |
| 1 V, 0.4 V | 6.397e-05 | 1.221e-05 | 1.644e-05 |
| 1 V, 1.2 V | 6.275e-04 | 4.961e-04 | 5.278e-04 |
| 1.8 V, 1.8 V | 1.081e-03 | 9.483e-04 | 9.884e-04 |

Over the 20 points the current with the rule as it was is 1.14 to 18.6 times the one now. The values now and those with the rule taken out are the same in every digit that ngspice prints, at every point, in the operating point, the AC analysis from 1 kHz to 1 GHz and the noise at the gate. The model that ngspice has built in is another version of HiSIM2 and no reference for the digits; the values now are 0.69 to 0.96 times its values over the 20 points, and those of the rule as it was 1.09 to 13.8 times. The noise at the gate behind 1 kilohm, at 1 MHz and 1 V at the drain and the gate, was 4.791e-14 V/sqrt(Hz) and is 1.263e-14; the built-in model has 1.321e-14.

The statement is the drain current, `hisim2.va` line 4923:

```verilog
T1 = Vgp + beta_inv - 0.5e0 * ( 2.0e0 * Ps0 + Pds ) ;
```

With that one line written `T1 = Vgp + beta_inv - Ps0 - 0.5e0 * Pds ;`, which is the same value, the rule as it was compiles the model to the values of now: every value at every one of the 20 points. `Pds` is set to 0.0 before the loops of the model (line 2927) and assigned in them. With that one number written `1.0e-30`, and the statement as it is, the release v24.0.2mob compiles the model to the values of now as well (0.35445329875 mA at 1 V and 1 V, 6.2637715570 uA at 0.05 V and 0.4 V); with the two other places that set `Pds` to 0.0 changed instead, it does not. A module of five lines has the same: a sum times a factor in a loop, with a term that is zero when the loop is entered.

```verilog
ps = V(a, b); pd = 0.0;
for (i = 0; i < 2; i = i + 1) begin
    t = 0.5 * (2.0 * ps + pd);
    pd = pd + 0.1 * t;
end
I(a, b) <+ t;
```

The flow is `1.05 * V(a, b)`: 0.735 A at 0.7 V. It was 0 A, and is 0 A with the release v24.0.2mob. The propagation of constants takes `pd` for the constant 0 at first, because that is what reaches the loop from above; the rule made `0.5 * (2.0 * ps + 0.0)` the constant 0, with which `pd` stays 0 the next time round, and the assumption had confirmed itself. In HiSIM2 the statement stands behind the loops and nothing that it gives goes back into `Pds`; that the constant stays there as well is what the number at line 2927 shows, and was not followed through the propagation of constants.

*HiSIM_HV* (`w=1e-5 l=1e-5`, `coign=1 cothrml=1`): the drain current is the same at 20 operating points, and the transconductance at 1 Hz is the slope of the drain current with either library. The capacitances were other ones. The capacitance of the gate from the AC analysis, beside the one that the charge has (the current into the gate while the gate goes up at 1000 V/s, in a transient analysis, which takes the charge and not its derivative):

| Drain, gate | From the ramp | AC, the rule as it was | AC, now |
|---|---|---|---|
| 0.05 V, 0.4 V | 1.3865e-13 F | 1.2531e-13 F | 1.3865e-13 F |
| 1 V, 0 V | 1.4409e-13 | 1.4000e-13 | 1.4409e-13 |
| 1 V, 1.2 V | 3.2721e-13 | 3.1755e-13 | 3.2721e-13 |
| 1.8 V, 1.8 V | 3.3003e-13 | 3.2240e-13 | 3.3003e-13 |

At 11 of 15 operating points the capacitance with the rule as it was is 0.90 to 0.99 times that of the ramp, at 4 it is the same; now it is the same at all 15, to five digits. The noise at the gate differs with it (9.4057e-12 and 9.4094e-12 V/sqrt(Hz) at 1 MHz behind 1 kilohm, at 1 V and 1 V). It is the sum times a factor: with only the root of a square as it was, the capacitance is that of now.

*BSIM4* and *HICUM L2*: other code and the same values. BSIM4 at 75 operating points (the drain from -1 to 1.5 V, the gate from -0.8 to 1.6 V, the bulk from -1 to 0.3 V) with seven sets of model parameters, 2325 values of the operating point and of the AC analysis each; HICUM L2 at 40 operating points with nine sets, self-heating among them, 1545 values each: no value differs in a digit that ngspice prints (12). A root of a square is that square where the value is not negative.

Tests: in `mir_opt`, `sum_times_factor`, `sum_times_factor_simplifies`, `root_of_square`, `function_of_inverse` and `product_by_divisor` (`inst_combine/test.rs`) and `sum_with_zero_times_factor` (`const_prop/tests.rs`); the six failed before. In `openvaf/openvaf/tests/expressions/mod.rs`, modules `I(a, b) <+ f(V(a, b), V(c, b));` whose flow and whose two derivatives are compared with the expression calculated as it is written, at five pairs of potentials, with `-s` and without (a point outside the domain of a function is left out): `expressions_rewritten` (50 forms that a rule matches, each by its name; 15 of them had another value or derivative before), `expressions_generated` (240 expressions drawn at random, `EXPRESSION_SEEDS=n` for n seeds of 40; 29 differed before) and `expressions_in_a_loop` (4 forms; 3 differed). A reference of these tests that is wrong by 1e-9 in the value of one function, or by 1e-4 in its slope, is found (12 differences in the named forms, 70 in the generated ones). In the simulators: `local-probes/ngspice-ver_55/simplifier/run.py`, 850 checks: 23 forms at three potentials in ngspice with KLU, with Sparse and in VACASK; the operating point and the AC response of the module with the slope; the five contributions with noise; HiSIM2 as it is against HiSIM2 with the statement rewritten, at 21 operating points; the capacitance of HiSIM_HV against that of the ramp, at 15. The same probe has, as notes, what the release v24.0.2mob makes of the same sources: 18 of the 23 forms and the five contributions with other values, the drain current of HiSIM2 1.140 to 18.561 times that of the rewritten model, the capacitance of HiSIM_HV 0.9038 to 1.0000 times that of the ramp.

Local parameters
================
"IEEE Std 1364 Verilog local parameters, identified by the localparam keyword, are identical to parameters except that they cannot directly be modified with the defparam statement or by the ordered or named parameter value assignment, as described in 6.3. Local parameters can be assigned constant expressions containing parameters, which can be modified with defparam statements or module instance parameter value assignments." (Verilog-AMS 2023, 3.4.5). "Parameters declared within a named block have local scope and cannot be assigned outside the scope. Named and ordered parameter overrides at module instantiation can only affect parameters declared at module scope." (5.3.2). Both were parameters of the model like any other: a netlist could set `twice` of `localparam real twice = 2 * g;`, and `p` of a block.

- A local parameter is a `localparam` or a parameter that is declared in a named block. It is none of the parameters of the OSDI descriptor, so that the simulator does not see it and cannot set it. In ngspice `twice=5m` on the model line is "unrecognized parameter (twice) - ignored", and on the line of the instance it is the error "unknown parameter (twice)".
- Its value is that of its expression, with the parameters as the instance has them: with `(* type = "instance" *) parameter real w = 1.0;` and `localparam real area = 3 * w;` every instance has the area of its own `w`. For that a local parameter is kept with the instance, one value for each instance, whatever its `type` attribute says.
- `$param_given` of a local parameter is 0.
- A range of values of a local parameter is checked: `localparam real lim = 4 * g from [0:1);`. A value outside of it stops the simulation as `$fatal` does, with the message `local parameter lim is out of bounds`; for the parameter `p` of the block `top` it is `local parameter top.p is out of bounds`. (An out-of-range error of OSDI names a parameter of the descriptor, which a local one is not.) In ngspice: `OSDI(fatal) n1: local parameter lim is out of bounds`.
- An array can be a local parameter: `localparam real half[0:1] = '{0.5, 0.25};`.
- In a module that another one instantiates, a local parameter is not counted when values are assigned by order ("Local parameter declarations are not considered when assigning by order", 6.3.2): for `parameter real g; localparam real twice = 2 * g; parameter real h;` the two values of `leaf #(2m, 5m) x1(a, b);` are those of `g` and `h`. To name it is an error: `leaf #(.twice(7m)) x1(a, b);` is "'twice' is a local parameter of module 'leaf' and cannot be set (instance 'x1')".
- `aliasparam t = twice;` is an error for a local parameter, "'twice' is a local parameter and cannot have the alias 't'": an alias "allows an alternate name to be used when overriding module parameter values" (3.4.7).
- The errors of the parameters of an instantiation are reported in every file now: `resistor #(.rr(1e3)) r1(in, out);` for a module without a parameter `rr`, and one value too many in an assignment by order. They were reported only in a file that also had an unknown module or a module that instantiates itself; in any other file the value was dropped and the file compiled.

A parameter that is not local and whose default is made of a parameter of the instance (`(* type = "instance" *) parameter real w = 1.0; parameter real area = 3 * w;`) follows the instance as well: see [Parameter dependence](#parameter-dependence-a-parameter-that-reads-one-of-the-instance). (Until that change it had the value that the default of `w` gives it, for every instance.)

Tests: `local_params_hidden` (the descriptor, eight sets of parameters of the model and of the instance, two instances of one model, the name of a parameter of the instance that is out of its range), `local_params_out_of_range` (the message and its level for a `localparam` and for the parameter of a block, and no message inside of the range), `local_params_by_order`, `arrays_parameters` and `arrays_parameter_scopes` (a local array), the ui tests `local_params.va` and `instantiation_overrides.va`, and the snapshot of HiSIMSOTB, which loses its one `localparam` (`TN`). Each with `-s` and without.

Checked in ngspice with `-s` and without: 58 checks in `local-probes/ngspice-ver_55/localparam` (seven models, of which the compiler refuses two, 13 netlists that work and three that ngspice has to refuse).

Parameter dependence: a parameter that reads one of the instance
================================================================
"A parameter (for example, gate_cap) can be defined with an expression containing another parameter (for example, gate_width or gate_length). Since gate_cap depends on the value of gate_width and gate_length, a modification of gate_width or gate_length changes the value of gate_cap." And: "In the following parameter declaration, an update of gate_width, whether by a defparam statement or in an instantiation statement for the module which defined these parameters, automatically updates gate_cap." (Verilog-AMS 2023, 6.3.4)

OSDI has parameters of the model and parameters of the instance (`(* type = "instance" *)`); the simulator sets those of the instance for each instance. A parameter of the model whose default value reads one of them has a value for each instance too:

```
(* type = "instance" *) parameter real w = 1.0;
(* type = "instance" *) parameter real l = 2.0;
parameter real area = w * l;      // follows w and l of the instance
parameter real cap = 3 * area;    // and so does what reads it
```

Before, the value of `area` was worked out once, for the model: an instance with `w=3` had `area = 2` in ngspice and in VACASK, and the current that the module makes of it was wrong by that factor.

- Where such a parameter is not given, it has the value of its expression with the parameters as the instance has them. Given on the model line it has that value, for every instance.
- For the simulator it is what it was, a parameter of the model: the descriptor lists it with the parameters of the model, at the place of its declaration, and it is set on the model line and not on the instance line. The descriptor of no module changes. Inside of the library its value is kept with the instance.
- It follows through other parameters (`cap` above) and through a local parameter: `localparam real half = w / 2; parameter real quarter = half / 2;`. A local parameter that reads parameters of the model only (`localparam real twice = 2 * g;`) does not make what reads it follow.
- It follows through an analog function as well: with `fe = x * w;` in the function `fe`, `parameter real area = fe(3.0);` has for each instance the value that `parameter real area = 3.0 * w;` has. So it is where `fe` is called by the function that the parameter calls, where the function asks `$param_given(w)`, where it reads an element or the whole of an array parameter of the instance or a parameter of the model that follows, and where a bound of the range makes the call: `from [0:fe(1.0))` is checked for each instance. A function that reads parameters of the model only does not make the parameter follow. Before, such a parameter had the value of the model for every instance: 6 for an instance with `w = 5` where `w` is 2 by default.
- A hierarchical system parameter has a value for each instance: `parameter real mult = 2 * $mfactor;` follows the instance (6.3.6). So does `parameter real seen = $param_given(w) ? 1.0 : 2.0;`.
- The range counts as the default value does: `parameter real lim = 0.5 from [0:w);` is checked for each instance, with its `w`, and the error is that of the instance. Before it was checked once, for the model: an instance with `w=0.25` ran, and a netlist with `lim=2.5` on the model line and `w=3` on every instance was refused. `$fatal` in an analog function that such a value calls counts the same way: it ends the set-up of the instance (see [What the default value and the range of a parameter may read](#what-the-default-value-and-the-range-of-a-parameter-may-read)).
- An array parameter follows as a whole if one of its elements does.
- `(* type = "model" *)` on such a parameter says what its declaration says without it.
- A parameter that reads parameters of the model only is worked out once for the model, as before.
- What a default value and a range cannot read (`$temperature`, `$vt` without an argument, `$abstime`, `$port_connected`): see [What the default value and the range of a parameter may read](#what-the-default-value-and-the-range-of-a-parameter-may-read).

A simulator can ask for the value that an instance works with: for such a parameter `access(inst, model, id, ACCESS_FLAG_INSTANCE)` returns a pointer to it in the data of the instance. That is the value given on the model line, if one is given, and the value of the expression for this instance otherwise, in the representation that the value of the model has (a `double`, an `int32_t` or a `char *`; for an array the first element, behind which the others follow). It is valid after `setup_instance` of the instance until a parameter changes, and it is for reading only. The same call returns NULL for a parameter of the model that reads none of the instance, and with `ACCESS_FLAG_SET` besides it returns NULL for both; without `ACCESS_FLAG_INSTANCE` the call is what it was. Without an instance (`inst` is NULL) there is no such value: with `ACCESS_FLAG_INSTANCE` the call returns NULL for every parameter of the model. The descriptor and the version of OSDI do not change, and nothing marks such a parameter: a simulator asks. See the [OSDI 0.5 header file](openvaf/osdi/header/osdi_0_5.h).

Models of the compiler's integration tests with such parameters (their declarations are made by macros):

| model | parameter | what reads a parameter of the instance |
|---|---|---|
| BSIM-CMG | `LSP` | the default value, `0.2 * (L + XL)` |
| BSIM-CMG | `DELTAPRSD` | the range, `(-FPITCH:inf)` |
| BSIM6, BSIM-BULK, BSIM-IMG | `XGL` | the range, `(-inf:L*LMLT+XL)` |
| BSIM-BULK | `LH` | the range, `(0.0:L)` |
| HiSIM2, HiSIM-HV | `PARL2`, `LP` | the ranges, `(-inf:L)` and `[0:L]` |
| HiSIM-HV | `RDRDL1`, `RDRDL2` | the ranges, `(-(LDRIFT1+LDRIFT2):inf)` and `[0:(LDRIFT1+LDRIFT2))` |
| HiSIM-SOTB | `PARL1`, `PARL2` | the ranges, `(-L/2:inf)` and `(-inf:L)` |

For these, `LSP` of BSIM-CMG that is not given is `0.2 * (L + XL)` with `L` of the instance where it was that of the default `L`, and the ranges are those of the instance.

Tests: `param_dependence_follows` (the descriptor; 19 sets of parameters on the model line and on the instance line; an array given as a whole; three instances of one model), `param_dependence_range` (inside and outside of the range for `w` of the instance line and of the model line) and `params_follow_the_instance` in `sim_back` (which parameters follow). Through a function: `param_dependence_follows_function` (each read in a function beside the same read written in the parameter, for three instances of one model and with the parameter of the instance on the model line, with `-s` and without) and `params_follow_the_instance_through_functions` in `sim_back`. The descriptors of the models of the integration tests are the ones that were recorded before. Checked in ngspice and in VACASK with `-s` and without: 86 checks in `local-probes/ngspice-ver_55/param-dependence` (every one of 11 model lines with every one of 7 instance lines, `w` and `l` from 1e-9 to 1e9, 2000 instances of one model, `w` of an instance altered ten times between analyses, the value of the model changed with `altermod`, 13 netlists for the range). For `access`, tests of the compiler: `param_dependence_access_real`, `_given`, `_range`, `_integer`, `_arrays`, `_strings`, `_mfactor`, `_others` and `_null_instance` (two instances of one model, each with its own value; an instance and a model that are altered; values from 3e-30 to 4e15 and of both signs; a real, an integer, a string and an array of each; a parameter that follows by its range alone; `$mfactor`; what `access` returns as before; a NULL `inst`), each with `-s` and without. The 86 checks in the simulators are not checks of this call.

What the default value and the range of a parameter may read
============================================================
"[...] the initializer, shall be a constant expression, that is, an expression containing only constant numbers and previously defined parameters." (Verilog-AMS 2023, 3.4) And where `$param_given` is described: "Note that $temperature is not a constant_expression, so it cannot be used as the default value of the parameter tdevice." (9.19) A constant expression may call an analog function: "constant_analog_function_call ::= analog_function_identifier { attribute_instance } ( constant_expression { , constant_expression } )" (A.8.2).

The value of a parameter is computed where the model is set up: without a temperature, a time and the ports of an instance. The default value of a parameter, a bound of its `from` range, a value or a range of its `exclude` and the value of a `localparam` must not read them:

- `$temperature`, `$vt` without an argument (the thermal voltage at `$temperature`), `$abstime` and `$port_connected(p)` are an error at the call: `parameter real t = $temperature;` is "'$temperature' is not allowed in constants". So it is for a parameter of the model and of the instance, for a real, an integer, a string and an element of an array, in an arm of `?:` and in the argument of a function (`exp($vt)`). Each call is one error; the range of an array, which every element has, is reported once.
- A call of an analog function that reads `$temperature`, `$vt` or `$abstime`, itself or through the functions it calls, is the same error at the call in the parameter, with a note that names the functions: "'ft2' calls 'ft', which reads '$temperature'". It is one error for one call, whatever the function reads. The function itself is legal: in the analog block and in the initial value of a variable.
- Such a function must not call `analysis()` or `$table_model` either, and it must not read a parameter that is declared after the parameter with the call: where the model is set up no analysis runs, the samples of a table are those of an instance, and a parameter that is declared afterwards has no value yet. With `parameter real p = g(1.0);` and `parameter real q2 = 4.0;` below it, `g = analysis("dc") ? x : 2.0 * x;` is "analysis function 'analysis' is not allowed in constants", `g = $table_model(x, "t.tbl", "1L");` is "'$table_model' is not allowed in constants" and `g = x * q2;` is "definition of 'p' references parameter 'q2' defined afterwards": the messages of the same read written in the parameter itself, at the call, with the note of the functions ("'h' calls 'g', which reads 'q2'"). A `localparam` that is declared afterwards and an element of a later array are such a parameter (`arr[1]`, and `arr[i]`, for which the first element is named), and so is a later array that the function reads as a whole (`t = arr;`, `fsum(arr)`), which is named by the name of the array: "definition of 'p' references parameter 'arr' defined afterwards". It is one error for one call here too. The reads are taken in the order of the text of the function, but the arguments of a call are looked at before the call itself: `g = $table_model(q2, "t.tbl", "1L");` names `q2`.
- The other functions that the compiler calls analysis functions are refused in such a function as `analysis()` is: `ac_stim`, `white_noise`, `flicker_noise`, `noise_table` and `noise_table_log`. `g = x + white_noise(1.0, "n");` is "analysis function 'white_noise' is not allowed in constants" at the call in the parameter, the message of `parameter real p = white_noise(1.0, "n");`.
- An array parameter that is declared afterwards is such a parameter in the value of the parameter itself too, with one error at each read: with `parameter real arr[0:1] = '{1.0, 2.0};` below it, `parameter real p = arr[1];` is "definition of 'p' references parameter 'arr[1]' defined afterwards", `fsum(arr)` names `arr`, and `arr[k]` with a parameter `k` names the first element, `arr[0]`. Before, the compiler ended with a panic for each of them.
- The initial value of a variable is computed for an instance, which has the tables and every parameter and no analysis: `real x = g(1.0);` with `analysis()` or another of the analysis functions in `g` is the same error, and `$table_model` and a parameter that is declared below the variable are read there as before.
- The rule goes by the text of the function, as it does for `$temperature`: a read that the call does not reach or does not use counts. These compiled before and are errors now: `parameter real p = g(1.0);` with `begin if (x > 100.0) g = analysis("dc"); else g = x; end` in `g`, where the argument 1.0 does not take the branch, and with `real t; begin t = q2; g = x; end`, where nothing uses what was read. A noise function in a called function compiled before as well: the parameter had the value of the function without the noise, and the module had no noise source of it.
- As before, such a function may read a parameter that is declared before the parameter with the call, wherever the function itself stands, and it may ask with `$param_given(q2)` whether a later parameter is given. The analog block may call such a function, with any of these reads.
- `$port_connected()`, `$simparam()` and `$simparam$str()` that are written without an argument are the error of the argument count ("invalid argument count: expected 1 arguments but found 0"; for `$simparam`, "expected at least 1 arguments but found 0") and no other message, in a parameter as in a variable, a function and the analog block. Before, the compiler ended with a panic there ("index out of bounds"): for `$port_connected()` in each of these places, for the other two in a parameter and in the initial value of a variable.
- A value in an instantiation (`leaf #(.g($temperature)) x1(a, b);`) is reported in the text that the instantiations of the file are flattened to (`<file>__elaborated.va`, on its line `parameter real x1__g = $temperature;`), once for each instance of an array of instances, and a read that a macro brings is reported at the definition of the macro.
- Before, a read that was left in the value made the compiler end with a panic ("attempted to read undefined value") and leave object files beside the output. A read in a part of the value that the compiler removed compiled: `parameter real p = (0 ? $temperature : 1.0);` was 1 and `parameter real p = 0.0 * $temperature;` was 0, and so it was with a read in a branch of a function that the call does not take and with one that a macro switches off (``(`USE_T ? $temperature : 1.0)`` with `` `define USE_T 0 ``). These are refused now as well. In each case the file is refused like any other with an error: `openvaf-r` ends with the exit status 65 and writes no file.
- Such a function may have variables. Each call starts with their initial values, zero and the empty string without one: the set-up of a model has nothing that an evaluation left. With `real t = 2.0;` and `begin t = t + 1.0; g = x * t; end` in `g`, `parameter real p = g(1.0);` is 3, `g(1.0) + g(1.0)` is 6 and `g(1.0)` in a parameter below them is 3 again. With `-s` it is the same, and the set-up neither reads nor writes what the variable keeps for the analog block, which calls the function as before. Before, the compiler ended with a panic for a function that read a variable of its own which it had not assigned.
- What the initial value of such a variable reads is read by the parameter with the call, like a read in a statement of the function: with `real t = $temperature;` in `ft`, `parameter real p = ft(1.0);` is "'$temperature' is not allowed in constants" with the note "'ft' reads '$temperature'", also where the function does not use `t`. With `real t = qi;` and a parameter `qi` of the instance, `p` follows the instance.
- It may have loops: with `for (i = 0; i < 3; i = i + 1) g = g + x;` in `g`, `parameter real p = g(1.0);` is 3. So it is for `while` and `repeat`, for a loop in a loop, for a count that is a parameter and for a loop that `break` or `return` leaves. Before, a loop that read an argument of the function was a panic, in its statement or in its condition alone (`for (i = 1; i <= n; i = i + 1) s = s + i;` with the argument `n`), and so was `break` or `return` in a function that a parameter of the instance or a `localparam` called.
- `$fatal` in such a function counts as the range does: it ends the set-up that works the value out. For a parameter of the model that does not follow the instance that is the set-up of the model: with `if (q > 5.0) $fatal(0, "q is %g", q);` in `g`, `parameter real p = g(1.0);` ends the set-up of a model with `q = 7`. For a value that is kept with the instance (a parameter of the instance, a parameter of the model that follows the instance, a `localparam` that reads one of these or `$mfactor`, and the bounds of these) it is the set-up of each instance that reaches the `$fatal`, and only that: the set-up of the model does not end with it, prints nothing and sets no flag, whatever the model line has. With `(* type = "instance" *) parameter real qi = -1.0;` and `if (x > 0.0) $fatal(0, "x is positive");` in `ffc`, `parameter real p = ffc(qi);` under a model line with `qi = 3` ends the set-up of an instance that gives no `qi`, and an instance with `qi = -2` runs. So it is for a parameter of the instance that reads parameters of the model only (`(* type = "instance" *) parameter real p = ffc(q);`): an instance may give it, and its range is checked by the set-up of the instance too. The model keeps zero, or the empty string, for a value that it left at a `$fatal`, also where only a bound runs the `$fatal` and the default value is a number; of an array it keeps the other elements, and a value that is given stays. What reads it by the way that the values of the model take, directly or through other values, is not worked out in the set-up of the model either (a default value, a bound, an excluded value, the value of a `localparam`), and the model keeps zero or the empty string for the parameter there too; a parameter that reads no such value has the copy that it always had. A parameter counts as left in this way, for what reads it, where the set-up of the model did not work its value or its range out to the end, at a `$fatal` or at a read of a value that was left: the model keeps the value that the model line gives for it, if it gives one, and what reads it is not worked out. A value that the model line gives where only the default value would have read such a value is a value like any other, and what reads it is worked out. With `parameter real pf = fchk(qi);` and `parameter real pl = fdbl(pf);`, where `fdbl` doubles its argument in a loop until it is 100 or more, the set-up of a model with `qi = 9` returns and keeps zero for both, an instance with `qi = 2` has `pl = 128`, and an instance without `qi` ends its set-up with "fchk 9". With `parameter real pr = 170.0 from [fdbl(pf):inf);` and `parameter real pz = pr + 1.0;` behind that `pf`, a model with `qi = 9` and `pr = 170` keeps 170 for `pr` and zero for `pz`; and `parameter real pl = (qi < 5.0) ? fdbl(pf) : 55.0;` is 55 in a model with `qi = 9`, whose values do not take the arm that reads `pf`. `$strobe`, `$display`, `$write`, `$warning`, `$error`, `$info`, `$finish` and `$stop` in such a value run in the set-up of the instance alone as well. A `localparam` that reads parameters of the model only is not of these: `localparam real lm = fchk(q);` has one value for the model and all its instances, and a parameter of the model that reads it (`parameter real p = lm + 1.0;`) does not follow the instance. Its `$fatal` ends the set-up of the model, before anything reads `lm` there, and the set-up of each instance: with `if (x > 5.0) $fatal(0, "fchk %g", x);` in `fchk`, the set-up of a model with `q = 9` ends with "fchk 9", also where the model has no instance. Its other tasks run in both set-ups. Its range does not do that: `lm` outside of its range is reported by the set-up of an instance only. Before, `$fatal` in a value that is kept with the instance was a panic of the compiler, and the other tasks ran in the set-up of the model as well, for the value that the model had.
- A default value that always runs `$fatal` makes a parameter that has to be given: `parameter real p = need(1.0);` with `$fatal(0, "p is not given");` in `need` compiles, the set-up of a model without `p` ends with the fatal error, and a model with `p = 5` runs, also where another value asks `$param_given(p)`, in front of `p` or behind it. For a parameter that is kept with the instance it is the set-up of an instance that has no `p`. A bound, an excluded value and the value of a `localparam` that always run it are an error of the compilation, as no value passes: "the value or the range of parameter 'lim' of module 'm' always runs $fatal", with the exit status 65 and no file. A loop that is never left is "the value or the range of parameter 'p' of module 'm' never ends", in a default value as in a bound, also where a `$fatal` that a parameter decides stands in front of the loop (`if (q > 5.0) $fatal(0, "no");` and then `while (x > 0.0) wf = wf + 1.0;`, called with 1). The compiler reports these where its folding of constants shows them: `$fatal` in the seventh pass of a loop of ten compiles, and the set-up ends with the fatal error where the value is worked out. A loop that a parameter decides, or that only a `$fatal` under the condition of a parameter leaves, is the source's own: it compiles in a default value, and a set-up that reaches it with such values does not return (with `while (x > 0.5) begin t = t + 1.0; if (c > 5.0) $fatal(0, "inside %g", c); end` in `fni`, `parameter real p = fni(1.0, q);` ends the set-up of a model with `q = 9` with "inside 9", and the set-up of a model with `q = 1` does not return). The set-up of the model works out a default value that follows the instance from the values of the model as well, so a loop that does not end for those does not return there, even where every instance gives other values.
- The initial value of a variable of a function is a constant expression ("real_identifier = constant_expression", Syntax 3-1), and an argument is none: `real t = x;` in `fin` is "the initial value of variable 't' reads the argument 'x' of the analog function 'fin'", at the read, wherever the function is called and where nothing calls it. So it is for an output and an inout argument, for an element of an argument that is an array, and for the value of the function (`real t = fname;` is "the initial value of variable 't' reads the value of the analog function 'fname'"). An element of an array of variables of the function is a variable, as the name of one is: `real w[0:1]; real t = w[0];` is "constant expressions must not contain variable references", by a number as by an index, and so is such an array that is passed to a function as a whole (`real t = fsum(w);`); an array parameter that is passed as a whole is a constant. An initial value that calls a function which leads back to its own function is the error of a ring of calls, "the analog function 'f' calls itself": an analog function "shall not call itself directly or indirectly, i.e., recursive functions are not permitted" (4.7.3). Before, `real t = x;`, `real t = w[0];` and `real t = fsum(w);` ended with a panic where a parameter or the analog block called the function, and compiled where nothing did; where the array went to an output argument of the function that is called (`real t = fwr(w);`), the compiler made a library also where the analog block called the function, with a value that the text does not give, and that is the error now as well.
- Not repaired: the compiler still ends with a panic where the value of a parameter or the analog block calls an analog function in which a parameter is declared (`parameter real k = 2.0;` in the function). It also does where the initial value of a variable of the module (`real v = g(1.0);`) calls a function that reads a variable of its own before it assigns it, or one with a loop that reads an argument, in its statement or in its condition alone. And it does where the initial value of a variable of the module reads an element of an array of variables of the module or passes the array to a function (`real w[0:1]; real t = w[0];`, `real t = fsum(w);`), and where the value of a parameter reads such an element (`parameter real p = w[0];`).
- A variable is no parameter: `real x = $temperature;` has the temperature of the instance as its initial value, `real x = $abstime;` the time of the evaluation, and `$vt`, `$port_connected(p)` and a function that reads them are read there as before.

What they may read beside numbers and the parameters that are declared before them (another parameter, a `localparam`, the target of an `aliasparam` by its name or by the alias), with the values as before:

- `$vt(300)` and `$vt(q)` with a parameter `q`, the thermal voltage at a temperature that is given: 0.025851997154882865 for 300.
- `$param_given(q)`: 1 where `q` is given, else 0.
- `$simparam("name")`, `$simparam("name", value)` and `$simparam$str("name")`: what the simulator has where the model is set up. The lint `variant_const_simparam` warns of it ("call to $simparam in a constant is evaluated before the simulation") for a name other than those that the compiler takes as fixed, as `tnom` and `module`.
- The hierarchical system parameters `$mfactor`, `$xposition`, `$yposition`, `$angle`, `$hflip` and `$vflip`: with `parameter real mult = $mfactor;` an instance with `$mfactor = 2` works with 2 (see [Parameter dependence](#parameter-dependence-a-parameter-that-reads-one-of-the-instance)).
- An analog function of numbers, of its arguments, of the parameters that are declared before the parameter with the call (also an element of an array and an array as a whole, `fsum(arr)`), and of `$vt(x)`, `$param_given(q)` and `$simparam`. A function that reads a parameter of the instance makes a parameter of the model that calls it follow the instance (see [Parameter dependence](#parameter-dependence-a-parameter-that-reads-one-of-the-instance)). Not one of the hierarchical system parameters: a function that reads `$mfactor` or another of the six is refused at the read, "'$mfactor' was not found in the current scope", as before.
- The alias of an `aliasparam`, for the parameter that it stands for: `aliasparam al = q;` with `parameter real p = 2.0 * al;`. The standard does not have it: "The alias_identifier shall not occur anywhere else in the module; in particular, it shall not conflict with a different parameter_identifier, and the equations in the module shall reference the parameter by its original name, not the alias." (3.4.7) In an analog function the alias is not found: `g = x * al;` is "'al' was not found in the current scope".
- With `-s`, `$arandom(seed)` and `$rdist_*(seed, ...)` with a constant seed: the first value of the sequence of the seed. As a bound of a range and as a value that is excluded it is that number too, the one that the same call gives as a default value: `parameter integer k = 2000000000 from [$arandom(1):inf);` has the bound 933599716. (The bound was 0 there, and 0 was the value that `exclude` refused.)

What was refused before is refused as before, with the same messages: `analysis()`, a noise function, `V()` and `I()`, an analog operator, `$limit`, `$table_model`, a variable, a parameter that is declared afterwards, and a random function that is not one of the above.

Tests: the ui tests `param_const_errors.va` (each error on its line, with `-s` and without: every one of the four in a default value of a parameter of the model and of the instance, of an integer and of an array, in both bounds of `from`, in a value and a range of `exclude`, in a `localparam`, in `?:` and in an argument; `$temperature`, `$vt` and `$abstime` through one function and through two, `$temperature` through three; two calls on two lines; the range of an array; functions that call each other), `param_const_removed.va` (the reads that the compiler removed, which compiled before: the arm of `?:` that is not taken for each of the four, the operand that `&&` and `||` do not need, a product with zero and a difference, such an arm in a bound, in a value that is excluded, in a parameter of the instance and in a `localparam`, a read in a function that the call does not reach or use, and behind a macro), `param_const_other_errors.va` (a call with an error of its own, which has two errors: `$port_connected` of a net that is no port and `$temperature(1)`; a read in an argument of `$simparam`; a parameter of a named block) and `param_const_accepted.va` (no message); `param_const_refused` (the reads in the places of a parameter, with `-s` and without: each is refused, the compiler does not panic and leaves no file), `param_const_reported_at` (where the error is reported for a value in an instantiation, for an array of two instances, for a read that a macro brings and for a read in the module of an instance), `param_const_accepted` (the values of what is accepted and of the initial values of the variables, at three temperatures, with `q` given and not, with `$mfactor`, with a port that is not connected, and the bounds of three ranges), `random_param_range` (the bound and the excluded value of `$rdist_uniform`, `$rdist_normal` and `$arandom` to the last bit, for a parameter of the model and of the instance) and `random_param_range_functions` (`$rdist_uniform`, `_normal`, `_exponential`, `_poisson`, `_chi_square`, `_t`, `_erlang` and `$arandom` with the seeds 1, 2 and 12345 and with arguments over three decades and more: `from [call:inf)` accepts the number of the call and refuses the next one below it, `exclude call` refuses that number only).

Tests of what a function may contain: the ui tests `param_const_function_errors.va` (each error on its line, with `-s` and without: `analysis()`, `$table_model` and a later parameter through one function in a default value of a parameter of the model and of the instance, of an integer and of an array, in both bounds of `from`, in a value and a range of `exclude`, in a `localparam`, in `?:` and in an argument, and through two functions and through three; a later `localparam`, an element of a later array and one that an index selects; two calls in one value, and one in the argument of the other; functions that read two of them; two parameters that read each other; functions that call each other; the initial value of a variable and of an array of variables), `param_const_function_removed.va` (the reads that the compiler removed, which compiled before: in a branch that the argument does not take, in one that nothing takes, in the arm of `?:` that is not taken, in a product with zero, for a variable that is not used and behind a macro) and `param_const_noarg.va` (the three calls without an argument in a parameter, in a variable, in a function and in the analog block); `param_const_function_refused` (these reads through 1, 2 and 40 functions in the places of a parameter and of a variable, with `-s` and without: one error at the call with the note of all the functions, no panic and no file), `param_const_function_accepted` (what is compiled as before, without a message), `param_const_noarg` (the three calls in each place: the one error) and, in `param_const_accepted`, the values of a function that reads an earlier parameter, of `$param_given` of a later one, of 40 functions that call each other and of `analysis()` in a function that the analog block calls.

Tests of the variables, the loops and `$fatal` of a function: the ui test `param_const_function_variable.va` (each error of a read in an initial value on its line, with `-s` and without); `param_const_function_variable` (the values for the model and for two instances; the same function in two parameters, twice in one value and in the analog block; the data of an instance before and after a set-up), `param_const_function_loop` (the three kinds of loop with 0 to 1000 passes, loops in loops, `break` and `return`), `param_const_function_fatal` (`$fatal` that always runs through 1, 3 and 40 functions in the places of a parameter: a library for a default value, the error and no file for a bound, an excluded value and a `localparam`; under a condition, for the model and for the instance), `param_const_function_fatal_places` (each place of a call beside its range twin: which set-up ends, with the deciding parameter on the model line and on the instance line), `param_const_function_fatal_review` (two instances of one model, with the deciding parameter given on either line), `param_const_function_fatal_stops` (what the model keeps, for a real, an integer and a string, and a loop that `$fatal` leaves), `param_const_function_tasks` (the other eight tasks in seven places), `param_const_function_fatal_local` (a `localparam` that reads the model only and what reads it, beside its range twin: the set-up of the model ends with its `$fatal` and with nothing else), `param_const_function_fatal_default` (a default value that always runs `$fatal`, for a parameter of the model, of the instance, one that follows and an element of an array; `$fatal` behind a loop), `cli::fatal_in_param` (the two messages and the exit status; what compiles; a loop behind a `$fatal` that a parameter decides; `$param_given` of the parameter asked by another value, in front of it and behind it; a loop that a parameter decides), `param_const_function_given` (the set-ups and the values where another value asks `$param_given` of a parameter that has to be given), `param_const_function_stopped` (what reads a value that was left at a `$fatal`: the set-up of the model returns, each netlist with a time limit; a value of the model line whose bound reads such a value; a read in an arm that is not taken), the ui test `param_const_function_init.va` and `param_const_function_init` (an initial value that reads an argument, an element or the whole of an array of the function or leads back to its function: the errors at their places, for a function that a parameter calls, that the analog block calls and that nothing calls; an array parameter as a whole), `param_dependence_follows_function_variable` and `params_follow_through_the_variables_of_functions` in `sim_back` (a parameter that follows through an initial value), `param_dependence_follows_function_more` (strings, an output argument, one function name in two modules and the module of an instance) and, in `param_const_function_refused`, the reads in an initial value through 1, 2 and 40 functions.

Tests of arrays and of the other analysis functions: the ui tests `param_const_array_errors.va` (each error on its line, with `-s` and without: a later array as a whole through one function in the places above, through two functions and three, assigned to an array of the function, as an output argument, a local array and one with two ranges; an element, the whole array, an assignment pattern of elements and an index that is an expression in the parameter itself; a parameter of a named block; and what stays without a message: an earlier array, `$param_given` of a later one, the initial value of a variable) and `param_const_function_noise.va` (the five functions through a function in a parameter, in a bound, in a `localparam`, in the initial value of a variable and in a named block; in a branch that is not taken; through an output argument; with a later parameter in the argument of the noise function and behind it); `param_const_array_refused` (the reads of a later array in the places of a parameter: the error at each read, no panic and no file), `param_const_array_accepted` (the values with the array declared before: read in the parameter and through 1, 2 and 40 functions, with the array given on the model line and not, and the bounds of four ranges), `param_const_function_reported_at` (where these errors are reported for the module of an instance and for a value in an instantiation) and, in `param_const_function_refused`, the five functions and a later array as a whole through 1, 2 and 40 functions.

The repeat statement
====================
`repeat (count) statement` runs its statement a number of times that is fixed before the first pass: "repeat() executes a statement a fixed number of times. Evaluation of the expression decides how many times a statement is executed." (Verilog-AMS 2023, 5.9.1; the syntax is `repeat ( analog_expression ) analog_statement`, A.6.8, and the same with an `analog_function_statement` in an analog function).
```verilog
module sqroot(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    real x;
    analog begin
        x = 1;
        repeat (6) x = x - (x*x - V(a))/(2*x);    // six steps of Newton's method: x = sqrt(V(a))
        I(b) <+ g*x;
    end
endmodule
```
The language:
- The count is evaluated once, where the statement stands, before the first pass: "The repeat and while expressions shall be evaluated once before the execution of any statement in order to determine the number of times, if any, the statements are executed." (5.9.1). An assignment in the statement to a variable that the count reads does not change the number of passes: after `n = 2; repeat (n) n = n + 5;` the statement has run twice and `n` is 12. A function that the count calls runs once.
- The count is an integer. A real count becomes one as a real that is assigned to an integer variable does: "Real numbers are converted to integers by rounding the real number to the nearest integer, rather than by truncating it. Implicit conversion takes place when a real number is assigned to an integer. If the fractional part of the real number is exactly 0.5, it shall be rounded away from zero." (4.2.1.1). So `repeat (2.4)` makes 2 passes, `repeat (2.5)` 3, `repeat (3.5)` 4, `repeat (0.5)` 1 and `repeat (0.49)` none.
- A count that is zero or negative makes no pass (`repeat (-0.5)` is `repeat (-1)`).
- The count may be a number, a parameter, a variable, a voltage or a current, a comparison, or any expression of these. A string is an error (`type mismatch: expected integer value but found string literal`), and so is a net, a branch or a named event.
- Not allowed in a repeat statement, in its statement at any depth and in its count: "The following restrictions are applied to looping statements (repeat, while and for) except for analog_for statements, refer 5.9.3 - Analog filter functions are not allowed - Event control statements are not allowed - Contribution statements are not allowed" (5.9), "Analog operators are not allowed in the repeat, while and non-genvar for looping statements." (4.5.15), "cross() is not allowed in the repeat and while iteration statements." (5.10.3.1). Each is an error that names the repeat statement, marks it in the source next to what is not allowed (`in this repeat statement`, the innermost one), and says what to write instead:
  - an analog operator or filter function (`ddt`, `idt`, `idtmod`, `absdelay`, `transition`, `slew`, `last_crossing`, the Laplace filters, `$limit`): `analog operator 'ddt' is not allowed in repeat statements`. These are the functions that are refused under a condition that is not constant. They are refused wherever they stand in the statement: in the argument of a function, in an arm of `?:`, in an item expression of a `case`.
  - an event control statement, whatever its event (`initial_step`, `final_step`, `cross()`, `above()`, `timer()`, a named event, a list of events): `event control is not allowed in repeat statements`.
  - a contribution statement, direct (`<+`) or indirect (`:`): `branch contributions are not allowed in repeat statements`.

  One offence is one error. Where the surroundings of the repeat statement forbid the same thing, the error names them: an analog function, an analog initial block, a condition that is not constant, the statement of an event. An analog operator stands in front of the loop or behind it: `y = ddt(q); repeat (2) x = x + y; I(a, b) <+ idt(x, 0);`.
- Allowed in a repeat statement, as under a condition that is not constant: `limexp()`, `ddx()` and the noise functions. The standard counts `limexp()` among the analog operators ("One special analog operator is the limexp() function", 4.5) and `ddx()` as well (4.5.6), of which it says that it "is the only exception to this rule as it does not require an internal state to be maintained" (4.5.15). The compiler refuses in a repeat statement exactly what it refuses in a conditional statement, and these three it does not refuse there.
- A repeat statement stands wherever a statement does: in an analog block, in an analog initial block and in an analog function, in an `if`, in an arm of a `case` and in its default arm, in a `while` and a `for`, in an analog for-loop on a genvar (whose genvar the count may name), in the statement of an event control (where it may hold a trigger `-> a;`), and in another repeat statement. The count of an inner repeat statement is evaluated in every pass of the outer one, so it may depend on what the outer one changes. The statement may be the null statement (`repeat (3) ;`), a block, or a named block with variables of its own.
- Derivatives go through the passes as through the passes of any loop. The count has no derivative: a count that is a voltage makes no entry in the Jacobian.
- With `-s`, a variable whose only assignment is in a repeat statement is hidden state, also when the count is a positive constant (`repeat (3) x = V(a);`): the compiler does not conclude from the count that the loop makes a pass, so the variable may keep the value of the evaluation before. A `for` loop is the same. A variable that is assigned in front of the loop (`x = 0; repeat (3) x = x + V(a);`) is not hidden state.
- `repeat` is a reserved word ("Verilog-AMS reserves the keywords listed in Table B.1", Annex B). It names nothing: `real repeat;` and `begin : repeat` are syntax errors (`unexpected token 'repeat'; expected identifier`). An escaped identifier (`\repeat `) is a name, as the standard says ("An escaped identifier shall not be treated as a keyword").
- A `while` and a `for` on a variable are what they were. The standard forbids the same three things in them, and the compiler refuses a part of them: an analog operator, `@(cross())`, `@(timer())` and `@(a)` for a named event are refused in a loop whose condition is not constant (`analog operator 'ddt' is not allowed in conditions`). In a loop whose condition is the constant 0 they are accepted, except that `idt()` there, and with `-s` `@(initial_step)` there, stop the compiler with a panic. `@(initial_step)` in a loop whose condition is not constant and a contribution statement are accepted.

The limits:
- The passes are made at run time and take the time of a `while` loop that counts them: 10 000 000 passes of `x = x + 1u*V(a)` took about 10 ms per evaluation on the machine of the tests. A loop whose count and statement depend on parameters only runs once, in the setup of the instance; one that depends on a voltage or a current runs in every evaluation of the module. The count does not change the time of the compilation.
- The count is a 32 bit integer. A count outside of -2147483648 ... 2147483647, an infinity or a NaN is not defined by the standard. Here it makes the passes that an integer variable holds after the count is assigned to it (`integer k; k = n;`): a real above the range is the largest integer, one below it the smallest, and a NaN is 0 (see [Integer arithmetic at the edges](#integer-arithmetic-at-the-edges)). That is the same for a count that is written as a number and for one that is the value of a parameter or of a voltage:
  - `1e30`, `3e9`, 2147483648 (2^31), 4294967299 (2^32 + 3), `5e9` and +infinity make 2147483647 passes. One operating point of `repeat (1e30) x = x + V(a);` took 5.5 to 5.7 s in ngspice and 2.4 to 2.7 s in VACASK on the machine of the tests.
  - `-1e30`, -4294967293 (-2^32 + 3), -infinity and a NaN make no pass.
  - Before, only a count that is written as a number did that. As the value of a parameter or of a voltage the count wrapped around modulo 2^32: 4294967299 made 3 passes, -4294967293 made 3 passes although it is negative, `5e9` made 705032704 passes, and 2147483648, `3e9`, `1e30` and an infinity made none.
- `ddx()` whose result changes its own first argument in the loop, directly (`repeat (2) x = x + V(a) + ddx(x, V(a));`) or through another variable (`repeat (2) begin y = x*V(a); x = x + V(a) + ddx(y, V(a)); end`), makes the compiler run without end: the derivative of the loop variable then needs its own derivative of the next order, and so on without a highest order. A `while` and a `for` do the same; the same two statements written out without a loop compile. `ddx()` of a variable that the loop changes is fine where its result goes elsewhere (`repeat (3) begin x = x*V(a); y = y + ddx(x, V(a)); end`), and so is `ddx()` behind the loop.
- A nest of hundreds of repeat statements, one in the other, takes long to compile (400 deep: 4 s, a `while` nest of that depth 1 s; the time is spent in the code generation of LLVM). Twelve deep (4096 passes) compiles in 0.1 s.

Checked in ngspice and in VACASK, with and without `-s`, against modules without a repeat statement (the passes written out, a `while` loop with a counter of its own, the closed form) and against numbers worked out by hand: operating point, small signal, DC sweeps of a voltage and of the voltage that is the count (with every half from -0.5 V to 3.5 V), a sweep of the parameter that is the count, transients with `ddt()` and `idt()` behind the loop, a `timer()` event in ngspice with a trigger of a named event in the loop, the lines of a `$strobe` in the statement. The derivative of every output is also held against a finite difference of the operating points, and a count that does not fit an integer against an integer variable that is assigned the same value.

Jump statements
===============
`break;` leaves the loop around it, `continue;` ends the pass of that loop, and `return expr;` leaves an analog function with its value: "Verilog-AMS HDL provides C-like jump statements break, continue, and return." "The continue and break statements can only be used in a loop. The continue statement jumps to the end of the loop and executes the loop control if present. The break statement jumps out of the loop. The continue and break statements cannot be used inside an analog for loop. Refer 5.9.3" "The return statement can only be used from within an analog user-defined function. In a function returning a value, the return statement shall have an expression of the correct type." (Verilog-AMS 2023, 5.11; the syntax is `return [ expression ] ; | break ; | continue ;`, A.6.5).
```verilog
module sqroot(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    parameter real tol = 1e-12 from (0:1);
    real x, d;

    analog function real clip;
        input x, lo, hi;
        real x, lo, hi;
        begin
            if (x < lo) return lo;
            if (x > hi) return hi;
            return x;
        end
    endfunction

    analog begin
        x = V(a) > 1 ? V(a) : 1;
        repeat (100) begin                    // Newton's method: x = sqrt(V(a))
            d = (x*x - V(a))/(2*x);
            x = x - d;
            if (abs(d) <= tol*x) break;       // the step is small: done
        end
        I(b) <+ g*clip(x, 0, 10);
    end
endmodule
```
The language:
- `break;` and `continue;` belong to the innermost `while`, `repeat` or `for` loop on a variable around them, also from inside an `if`, an arm of a `case` or a block of that loop. `break;` goes on behind the loop. `continue;` goes on with the condition of a `while`, with the step of a `for` (`i = i + 1`) and then its condition, and with the count of a `repeat`: a pass that `continue;` ends is one of the passes that the count allows.
- A loop may be one that only a jump leaves: `while (1) begin ... if (done) break; ... end`, or a `for` whose condition is a constant. The condition of a `break` may depend on a parameter, on a variable or on a voltage, and a loop may have several.
- `return expr;` gives the function the value `expr` and leaves it: "The return statement shall override any value assigned to the function name. When the return statement is used, the function shall specify an expression with the return of the correct type for the function." (4.7.2.2). The value is converted as that of the assignment `name = expr;` is: a real value for an integer function is rounded, a half away from zero (4.2.1.1), so that `return 2.5;` gives 3 and `return -2.5;` gives -3. A function whose value is a string returns one. An output argument has what the function left in it at that point. A function may still assign to its name and end without a `return`.
- What stands behind a jump in its block is never reached. It is compiled and checked, and is no error.
- Errors, each marked at the jump:
  - outside of a loop: `the break statement is outside of a loop`, `the continue statement is outside of a loop`;
  - in an analog for-loop on a genvar: `the break statement cannot be used in an analog for loop`. That loop has no pass left when the module runs: its statements stand there once for every value of the genvar. In a loop on a variable inside of an analog for-loop a jump belongs to that loop;
  - leaving the statement of an event control: `the break statement cannot leave the statement of an event control` for `while (...) @(initial_step) break;`. A jump is none of the statements that the statement of an event control can be (analog_event_statement, A.6.4). A loop inside of that statement has its own jumps;
  - `return` outside of an analog function: `the return statement is outside of an analog function`;
  - `return;` without a value: `the return statement of an analog function has no value`. Every analog function returns a value;
  - a value of the wrong type is the error of the assignment: `type mismatch: expected real value but found string literal`.
- `break`, `continue` and `return` are reserved words (Annex B): they name nothing, and an escaped identifier (`\break `) is a name.
- Derivatives go through a loop with jumps as through any loop: the passes that ran are the ones that are differentiated. The condition of a jump has no derivative. A loop that is left on a voltage makes its result a function of the voltage with steps, as an `if` on a voltage does.
- With `-s`, a variable whose only assignment is in a loop is hidden state as it was, with a jump in the loop or without: assign it in front of the loop.
- A `while` or a `for` loop whose condition is a number that is not zero, and that has no `break;` of its own and no `return`, is an error: `the loop is never left`. This is the lint `infinite_loop`: `(* openvaf_allow = "infinite_loop" *)` in front of the loop or `--allow infinite_loop` on the command line turns it off. Only the number is seen there: `while (1 == 1)`, `while (p)` with a parameter and a loop with a `break;` that is never reached pass.
- A module whose analog block cannot come to its end is refused, with its name and without the place of the loop: `the analog block of module 'm' never ends`. That is a loop that every evaluation comes to and whose condition the compiler finds to be always true: `while (1 == 1) x = x + 1;`, `i = 1; while (i) ...`, a function with such a loop that is called, and `while (1) ;` with the lint allowed. Before, the compiler stopped with a panic on each of these.
- What is left is a loop that the compiler cannot see through, like `while (p)` with a parameter that is not zero, and a loop without an end under a condition. They are compiled as they are written. Where such a loop does not end, the evaluation does not end and neither does the simulation, unless nothing uses what the loop works out: such a loop is removed like other code without an effect, whether it ends or not.

How it is compiled:
- A jump is a jump of the control flow graph: to the block behind the loop, to the block of the step or the condition, to the end of the function's statements where it is called. A loop or a function without a jump is compiled to what it was before.
- The compiler computes what does not depend on the operating point once, when an instance is set up, and a loop with a statement that does depend on it runs in the evaluation as a whole. It used to see such a loop by the branch at its head. A loop that is only left by a `break` has none there, so that the loops are now found as what they are in the control flow graph, sets of blocks that lead back to each other. That also corrected loops without any jump: a loop whose only statement that depends on a voltage is a `$strobe`, or an `if` with one, never ran its statement (`for (i = 0; i < 3; i = i + 1) $strobe("%d %g", i, V(a));` printed nothing).
- Where a branch is not needed (the set-up has none that depends on the operating point, and a loop whose values nothing uses is removed) it became a jump to its else side. In a loop without a branch at its head that leads around the loop for ever. The jump now goes to the side on which the function ends.

Tests: `jumps_loops` (nine loops with `break` and `continue`, eleven counts from -1 to 1000, three voltages: the current and its derivative), `jumps_heads` (eleven loops that only a jump leaves, the same counts, three limits and five voltages), `jumps_newton` (a loop that is left when the step is small: five tolerances from 1e-3 to 1e-15, from 1 to 100 000 passes allowed, seven voltages from 1 µV to 1 GV, with the derivative), `jumps_functions` (seven uses of `return`, four ranges, thirteen voltages), `jumps_strings`, `jumps_endless` (loops that nothing leaves: allowed and not reached, and six modules that are refused because their analog block never ends), `loops_prints` (the lines of five loops without a jump, seven counts from 0 to 1000, four voltages, two evaluations), each with `-s` and without; the errors in `test_data/ui/jump_errors.va` and `test_data/ui/infinite_loop.va`, the broken forms in `test_data/syn_ui/jumps.va`; in `mir_opt` the tests of `split_tainted` (which blocks are a loop, and that a statement in the body takes the whole loop to the evaluation) and of `branch_jumps` (which side a branch that becomes a jump takes).

Checked in ngspice with `-s` and without: 4282 checks in `local-probes/ngspice-ver_55/jumps`. 1960 operating points of the modules of the tests; 15 transient analyses of the loop of Newton's method, with tolerances from 1e-3 to 1e-15, from 10 µs to 1 s, up to 1000 periods (100 008 points), from 1 µV to 1e9 V, and behind a resistor, where the simulator needs the derivative of the loop (the root and the number of passes of every point against the same loop in Python); the lines of 75 loops that print; the example above. The compiler from before refuses the modules with a jump, and 31 of the 75 loops printed their lines.

Analog functions
================
"An analog user-defined function call is an operand within an expression." (Verilog-AMS 2023, 4.7.3). A call is compiled in place: the arguments get their values, the statements of the function follow, and the `output` and `inout` arguments are written back to the variables of the call.

- A call can stand in an argument of another call, of the same function too: `sub(10, sub(3, 1))`. The arguments of a function are the same places for every call of it, so the values of all arguments of a call are computed before the first of them is put in its place. Before, they were put in their places one by one, and a call of the function in a later argument left its own arguments where the outer call reads those in front of it: with `sub = x - y` the call above gave 3 - 2 = 1 instead of 8, without a message. The same held when the call in the argument reached the function through another function. A call in the first argument only (`sub(sub(a, b), c)`) was not affected.
- "The order of evaluation of the arguments to an analog user-defined function call is undefined." (4.7.3). Here it is the order in which they are written.
- A function has a real, an integer or a string as its value ("analog_function_type ::= integer | real | string", Syntax 4-5), and so has an argument of any direction. The value starts as zero or as the empty string ("This internal variable is initialized to zero (0) if the inherited type is numerical, or the empty string (“”) if a string", 4.7.2.1), and so does an `output` argument, which empties the variable of the call if the function does not assign it (4.7.2.3); an `inout` argument that is not assigned leaves the variable as it was. Before, a function with a string as its value or as an `output` argument stopped the compiler ("invalid function return type String").
- A function "shall not call itself directly or indirectly, i.e., recursive functions are not permitted" (4.7.3). Two functions that call each other, or a longer ring, are an error at every call of the ring, with the functions it leads through (`the analog function 'ping' calls itself`, `'ping' calls 'pong', which calls 'ping'`). Before, the compiler ran out of stack on such a module. Inside a function its own name is the variable that holds its value, so a function that names itself as a function is an error already (`expected a function but found variable 'self'`).
- An argument can be an array (4.7.1): "inout [0:1]a; input [0:1]b; real a[0:1], b[0:1];". The declaration of the array with the name of the argument makes it one. The range behind the direction is that of the declaration and can be left out (`input a; real a[0:3];`); if it is written and the declaration has another range or is no array, that is an error (`the argument 'x' has the range [0:2] and is declared as an array with the range [0:1]`). The elements are reals, integers or strings, the range ascending or descending, one range.
  - Inside the function the argument is an array variable of the function: `a[i]` with a constant index or one that is known when the module runs, `a = b;` and `a = '{...};` for the whole array, and the name alone where a function that is called takes an array.
  - A call gives such an argument an array of its size: the name of an array of variables or, for an `input` argument, of parameters, or an assignment pattern (`arrayadd(x, '{y, z})`, 4.7.3). The bounds need not be the same: the values go by their place from the left bound to the right one. An array that is named has elements of the type of the argument; the values of a pattern are converted one by one, as in the assignment of a whole array, and a pattern can hold a replication (`'{3{v}}`).
  - "If the output argument is defined as an array then the argument passed into the function must be an analog variable or an array assignment pattern of analog variables of equivalent size." (4.7.2.3), and so for an `inout` argument: an array of variables, or a pattern in which every value is a variable or an element of an array (`'{p0, x[k], p2}`; the index is that of the call), each once.
  - The call copies: "inout arguments are not “pass by reference”, but more closely related to “copy in” and “copy out”." (4.7.2.4). The elements of an `input` or `inout` argument get the values of the call before the statements of the function, those of an `output` argument start as zero or as the empty string, and behind the statements the elements of an `output` or `inout` argument are written to the variables of the call, all of them: an `output` array empties the elements that the function does not assign, an `inout` array leaves them as they were.
  - An element of an `input` argument is not assigned in the function (`write to input function argument 'x'`), as a single `input` argument is not. A function that `$limit` calls has no array argument.
  - The limits of an array variable hold: 2048 elements if an element is selected by an index that is known only when the module runs. An array argument costs what the array costs without the function: the module with a function over two arrays of 512 (1024) elements compiles in 5 s (13 s), its twin with the statements in place in 6 s (13 s).
- An argument is assigned its value: "The argument expressions are assigned to the declared inputs, outputs, and inouts in the order of their declaration." (4.7.3) A real value for an integer `input` is rounded, as it is where it is assigned to an integer variable ("If the fractional part of the real number is exactly 0.5, it shall be rounded away from zero.", 4.2.1.1): with `input k; integer k;` the call `f(2.5)` has `k = 3` and `f(-2.5)` has `k = -3`, whether the value is a literal, a parameter, a voltage or an expression of them. An integer value for a real input is converted. What is rounded has no derivative. Before, a real value for an integer input was an error (`type mismatch: expected integer value but found real value`).
- The variable of an `output` or `inout` argument has the type of the argument, and a variable of the other type is an error, as before ("the second two arguments must be real identifiers because they match up with the function outputs", 4.7.3). The values of a pattern for an integer array argument are converted.

- An argument can be an array with more than one range: `input x; real x[0:1][0:2];`, without a range behind the direction. A call gives it the name of an array whose ranges have the same numbers of elements, or a pattern of patterns.

A function can be left with `return expression;` (4.7.2.2), see [Jump statements](#jump-statements).

Tests: `functions_nested_calls` (13 forms: a call in the second argument, in both, four deep, in three arguments, of an integer function, with output arguments, inside a function, through another function, in a condition, in a loop; each a module and its twin with every such call assigned to a variable first: the same current and derivative, those of the definition) and `functions_strings` (a string as the value, unassigned, as an input, an output and an inout argument, against a twin without functions), with `-s` and without; the errors of a ring of calls in `test_data/ui/function_recursion.va`. Checked in ngspice with the modules of the first test over a DC sweep.

Tests of the conversion of an argument: `functions_argument_conversion` (15 statements, each with 12 sets of values and with `-s` and without: literals, a parameter, a voltage, expressions, the value of a call, a function with two integer inputs and a real one between them; the value, the current and its derivative; four calls that are refused; before, 11 of the 15 did not compile). Checked in ngspice with KLU and with Sparse and in VACASK over a DC sweep of 33 points with the halves among them (`local-probes/ngspice-ver_55/functions/convert.py`, 44 checks).

Tests of array arguments: `functions_array_arguments` (the example of the standard with its result "x[0] = 8 and x[1] = 16"; input arrays with the range in the declaration only, one descending; an array variable, an array parameter and patterns with a conversion, a replication and a call of the same function as what the call gives; an output array into an array, into a pattern of variables and into a pattern with a selected element; integer and string elements; an inout array that is left as it is; an argument given on to another function and assigned as a whole; against a twin with single variables and arguments and against the values worked out by hand), with `-s` and without; the errors in `test_data/ui/function_array_arg_errors.va` (what a call gives) and `test_data/ui/function_array_arg_decl_errors.va` (the declaration, a write to an input). Checked in ngspice with that module over a DC sweep, with a sampled FIR filter whose delay line a function shifts in the statement of an event (an inout array; three time scales, two sets of weights, with `-s` the weighted sum at five samples), and with arrays of 8, 64 and 512 elements as arguments.

A statement of `@(initial_step)` that computes from the parameters
==================================================================
"initial_step and final_step generate global events on the first and the last point in an analysis respectively." and "If no analysis list is specified, the initial_step global event is active during the solution of the first point (or initial DC analysis) of every analysis." (Verilog-AMS 2023, 5.10.2) With `-s` the statement of an event runs at its event only, and what it assigns is kept from one evaluation to the next.

Compact models compute in such a statement what follows from the parameters and the temperature, among it the choices that decide which nets are one node. The BSIM4 of `integration_tests` has `@(initial_step) begin ... end` around some 6800 lines, with `BSIM4rbodyMod`, `BSIM4rgateMod` and `BSIM4rdsMod` assigned in it and `if (BSIM4rbodyMod) ... else begin V(sbulk,b) <+ 0.0; V(b,bi) <+ 0.0; V(b,dbulk) <+ 0.0; end` behind it. A value that is kept is not known at the set-up of an instance, so with `-s` every such potential of zero was a branch of the module with a flow of its own (see [A flow on the branch of a potential of zero](#a-flow-on-the-branch-of-a-potential-of-zero), "A potential of zero that is not known at the set-up"): an instance of that BSIM4 had 16 unknowns of its own in ngspice with `-s` and 2 without.

With `-s` a variable now has the value that such a statement gives it in every evaluation, and the compiler computes that value at the set-up of the instance as it does without `-s`, where all of this holds:

- The statement stands at the top of the analog block: in the block itself or in a `begin ... end` of it, under no condition, in no loop and in no statement of another event. Every evaluation reaches it.
- Its event is `@(initial_step)` alone, without an analysis list and without another event in the list.
- The value depends on nothing that an evaluation can change: no potential and no flow, not `$abstime`, nothing that is kept from an earlier evaluation, no flag of an event or of the analysis (`analysis()`), nothing that the simulator is asked for with a call (`$simparam`). Parameters and `$temperature` are what the set-up knows.
- Nothing else assigns the variable: no statement in front of that one or behind it, and no other event.

Then the value at the event and the value that would be kept from it are the same in every evaluation from the first point of an analysis on, and it is the value that the statement computes from the parameters. The variable is no hidden state, and a potential of zero under it is a pair of nodes that the simulator collapses, as without `-s`.

What stays as it was:

- The system tasks of the statement (`$strobe`, `$display`, `$warning`, `$finish`, `$fatal`, `$discontinuity` ...) run at the event only.
- Every other variable that the statement assigns changes at the event only and is kept: one that samples the solution (`@(initial_step) v0 = V(a);`), a count (`n = n + 1`), one that a statement behind it assigns again (`@(initial_step) x = 0; ... x = x + 1;`), one that another event assigns too, one that is assigned under a condition in the statement without an `else` (`if (c) x = 1;` leaves the value that was kept otherwise), and the element of an array that an index of a loop selects (`for (i = 0; i < 2; i = i + 1) w[i] = p * i;`; `w[0] = p; w[1] = 2 * p;` and `w = '{p, 2 * p};` are values of the set-up).
- A statement none of whose variables qualifies runs at its event only. So does a statement under a condition (`if (1) @(initial_step) ...`), in a loop, with an analysis list or in a list with another event, and one that has something in it that must run at the event only and is no system task: the statement of another event, `-> ev`, `$bound_step`, a random number.

What differs from a statement that runs at its event only: the value follows the set-up, as it does without `-s`.

- A parameter or a temperature that changes without a first point of an analysis changes the value. Table 5-1 of the standard gives a sweep one first point ("d1 refers to the first point in the sweep; d2 through dN are subsequent points", with `initial_step` 1 at d1 and 0 from d2 on): a statement that runs at its event only would keep the value of the first point through a sweep of the temperature, and the value of the set-up is that of each point.
- An evaluation that no first point of an analysis preceded has the value already, where a kept value would be the initial value of the variable.

How it is done: the body of such a statement is lowered for its values, which every evaluation computes (what depends on parameters alone goes to the set-up of the instance, as without `-s`), and once more under the flag of the event for its system tasks and for the variables that change at the event only. `sim_back` finds the variables that qualify in a lowering of its own (`Context::detect_setup_statements`).

Measured with the BSIM4 of `integration_tests` and `-s`: in ngspice an instance has the unknowns that it has without `-s` for ten sets of parameters (2 of its own with the defaults, where it had 16; 8 with `rbodymod=1`, 4 with `rgatemod=3`, 12 with `rbodymod=1 rgatemod=3 rdsmod=1`), the same drain current and the same gain. The module keeps 28 variables from one evaluation to the next, where it kept 310. Its library with `-s` is the only one of the 112 of the integration tests that changes. It compiles in 21.4 s of processor time where it took 11.8 s, and in 404 MB where it took 376 MB: the body of its statement, some 6800 lines, is lowered twice. One lowering with the system tasks under the flag where they stand does not do: a branch on the flag in the body makes what is joined behind it a value that depends on the flag for the compiler, and the module had its 16 unknowns again.

Tests: `initial_step_structure` (29 modules whose variable `m` decides whether two nets are one node: with `-s` the nodes, the pairs of nodes for the set-up and the entries of the matrix are those without `-s` where `m` qualifies, and there is no pair where it does not), `initial_step_values` (the value of a variable in each of seven evaluations of two analyses, against what the standard gives and, where they agree, against the module without `-s`), `initial_step_tasks` (`$strobe` and `$finish` at the event only), `initial_step_follows_setup` (a second analysis at another temperature, and a new set-up between two points of one analysis), `setup_statements` in `sim_back` (the variables that qualify for 28 forms of the statement), and `step_events`. The modules of `switch_later` and of the generated port-flow tests have their statement under `if (1)`, so that their variable is one that is kept, and `switch_later` checks that it is. In ngspice and VACASK: `local-probes/ngspice-ver_55/initial-step/run.py`.

Which analysis runs: `analysis()` and the list of `@(initial_step)`
===================================================================
`analysis("ac", "noise")` and the list of a global event, `@(initial_step("ac", "dc"))`, ask which analysis runs. The module reads the answer from the flags that the simulator passes to each evaluation (`ANALYSIS_DC`, `ANALYSIS_AC`, `ANALYSIS_NOISE`, `ANALYSIS_TRAN`, `ANALYSIS_STATIC`, `ANALYSIS_IC` and `ANALYSIS_NODESET` of OSDI): a list is true if the flag of one of its names is set. Which flags are set in which evaluation is the simulator's side.

- With `-s` the statement of `@(initial_step(...))` runs in an evaluation that the simulator marks as the initial step and in which the list is true. Without `-s` the statement of a global event runs in every evaluation, whatever its list says.
- In the ngspice fork (from its commit `7027f0c28`) the statements of a module compiled with `-s` run as Table 5-1 of the standard has it: `@(initial_step)` in every analysis, `("dc")` in an operating point and at the first point of a DC sweep only, `("ac")` in an AC analysis only, `("noise")` in a noise analysis only, `("tran")` in a transient analysis only.
- For that, the fork tells a module that has an `@(initial_step)` statement the analysis of the job while the operating point is solved. In the operating point of an AC analysis such a module has `analysis("ac")` 1 and `analysis("dc")` 0, as in Table 4-22 of the standard, and likewise `analysis("noise")` 1 in that of a noise analysis.
- A module without an `@(initial_step)` statement is told what upstream ngspice tells: `analysis("dc")` is 1 and `analysis("ac")` is 0 in every operating point, also in that of an AC or a noise analysis, and `analysis("ac")` is 1 in the small-signal evaluation that follows it (`analysis("noise")` as well in a noise analysis). `analysis("static")` is 1 in all of them: it is the test for "an operating point is being solved" that does not depend on any of this.
- In the operating point of a transient analysis ngspice tells `analysis("tran")` 1, `analysis("static")` 0 and `analysis("ic")` 0, where Table 4-22 has 1 for all three. The last two are 1 in the first timepoint. This is open in the fork.

Measured in ngspice: `local-probes/ngspice-ver_55/analysis-list/istep.py` (the statements that ran after each of five analyses, 11 checks) and `run.py` (`analysis()` with a list against the single names in every evaluation, 32 checks).

Display tasks
=============
`$strobe`, `$display`, `$write`, `$debug` and the severity tasks `$info`, `$warning`, `$error` and `$fatal` take a list of arguments: strings with format specifications, values, and for the first four also null arguments (Verilog-AMS 2023, 9.4).

- The formats are `%d`, `%h`, `%o`, `%b`, `%c` and `%s`, the real formats `%e`, `%f`, `%g` and `%r`, `%m` for the name of the instance and `%%` for a percent sign. `%l` prints a placeholder.
- `%d` prints an integer in as many characters as it has, so `%0d`, the form of the standard's example ("%0d means write int in minimum width", 3.4.8), prints the same. So do `%0h`, `%0o` and `%0b`.
- A field width in front of an integer or string format is what C makes of it: `%5d` prints at least five characters with the value at the right, `%-5d` with the value at the left, `%05d` fills with zeros. This holds for `d`, `h`, `o` and `b` (`%08b` prints eight binary digits). A string and a character take a width and a `-` and are never filled with zeros: `%8s`, `%-8s`, `%3c`.
- The other flags of C (`+`, a space, `#`), a `*` and a precision go with the real formats only, which "have the full formatting capabilities available in the C language" (9.4.3): `%+08.3f`, `%*.*g`.
- A field width or a precision above 4095, the number of characters that C guarantees for one conversion, is an error.
- A value without a format is printed in decimal if it is an integer, as `%g` if it is a real, and as it is if it is a string. A comparison or a logical value (`x > 0`, `!k`, `a && b`) is the integer 1 or 0. A space is put in front of such a value unless the text before it ends in one.
- A null argument is one space: `$strobe("a", , "b");` prints `a b` ("Any null argument produces a single space character in the display.", 9.4.1). One comma behind the last argument is ignored, as in every call. The severity tasks take no null argument.
- An assignment pattern is not an argument of a system task (4.2.14): `$strobe('{1.0, 2.0});` is an error. Give the values one by one.

Before, `%0d` and every field width in front of an integer or string format were refused ("failed to parse format specifier; unexpected character d"), a comparison or an assignment pattern as an argument without a format stopped the compiler (a panic in `hir_lower/src/fmt.rs`), and a null argument was an error.

When a module prints is the simulator's side: the module passes the text to the simulator in the evaluation that reaches the statement. The ngspice fork prints it in every evaluation, also in an iteration that is not accepted, where the standard asks for accepted iterations only (9.4.6).

Tests: `display_widths` (every width form of every format, comparisons with and without a format, null arguments, with `-s` and without), `display_formats`, the ui test `display_args.va` (21 errors, each on its line), `null_arguments.va`. In ngspice: `local-probes/ngspice-ver_55/display/run.py`, 42 checks.

The operators of strings
========================
"Verilog-AMS provides a set of operators that can be used to manipulate combinations of string variables and string literals. The basic operators defined on the string data type are listed in Table 3-3." (Verilog-AMS 2023, 3.3)

- `==` and `!=` compare two strings, as before.
- `<`, `<=`, `>` and `>=` give the order of two strings: "Comparison. Relational operators return 1 if the corresponding condition is true using the lexicographical ordering of the two strings Str1 and Str2. Both operands can be of type string, or one of them can be a string literal which is implicitly converted to a string type for the comparison." (Table 3-3) An operand is a parameter, a variable, a literal, the value of a function or of a conditional operator. Before, each of the four was an error (`typed mismatch invalid function arguments`).
- The order is that of the bytes of the two strings, the one of C's `strcmp`: the first byte that differs decides, by its value from 0 to 255, and a string comes after each of its beginnings. `"ab" < "abc"`, `"" < "a"`, `"Z" < "a"` (capital letters come before small ones), and the bytes of a character that is not ASCII come after every ASCII character.
- Two literals are compared in the same way: `"b" > "abc"` is 1. The table speaks of operands of which at least one is of type string; of the literal alone the standard says that "In Verilog, string literals behave like packed arrays of a width that is a multiple of 8 bits", and two such arrays are compared as numbers, where the shorter one is the smaller one. An analog block of this compiler has no such arrays: a literal is a string wherever it stands, also in `==`.
- A string and a number have no order: `name < 1` is an error (`type mismatch: expected string value but found integer literal`).
- `sel ? "one" : "zero"` is a string: "If expression1 evaluates to false (0), then expression3 is evaluated and used as the result of the conditional expression. If expression1 evaluates to true (any value other than zero (0)), then expression2 is evaluated and used as the result." (4.2.12) The two values are literals, parameters, variables or any other string values; the condition is a number and can be known only when the module runs (`V(a, b) > 0.5 ? name : "lit"`). The value can be assigned, compared, be the expression of a `case`, an argument of a function or of `$strobe`, the default of a string parameter, a value of another conditional operator. Before, it was an error (`typed mismatch invalid function arguments`).
- A string and a number are no pair of values (`sel ? "a" : 1`), a string is no value for a real variable (`y = sel ? "a" : "b";`), and a string is no condition (`name ? "a" : "b"`): each is a `type mismatch` error.
- The order of two strings that the compiler both knows (two literals, or variables that hold literals) is computed when the module runs, not when it is compiled. Equality of two such strings is computed when the module is compiled, as before.

Not supported: the concatenation `{a, b}` and the replication `{n{a}}` of strings (`type mismatch: expected string value but found string[0:1] value`). Their value is a new string that is made when the module runs, and a module has no memory of its own for one.

Checked in ngspice with KLU and with Sparse and in VACASK, with `-s` and without (`local-probes/ngspice-ver_55/strings`, 80 checks): twelve models with eight sets of parameters each, swept over 13 voltages.

Tests: `strings_conditional` (10 statements, 4 that are refused), `strings_ordering` (11 statements, 3 that are refused) and `strings_nul_in_a_literal` (3 statements), each with `-s` and without and with 12 sets of parameters, among them an empty string, a string that is the beginning of the other, capital letters, a character that is not ASCII and two strings of 64 characters that differ in the last one; in `mir_opt` `order_of_two_string_constants` and `order_and_equality_of_string_constants`.

The direction of an unnamed branch
==================================
"There shall be at most one unnamed branch between any two nets or between a net and implicit ground (in addition to any number of named branches)." (Verilog-AMS 2023, 3.12) "I(n1,n2)  Accesses the current flowing in the unnamed branch between n1 and n2" (Table 4-16)

`I(c, a)` and `I(a, c)` are the flow of one branch, with opposite signs, and `V(c, a) <+ x;` is `V(a, c) <+ -x;`. The compiler gives the branch one direction, that of the first statement that contributes to it or reads its flow, and takes every access in the other direction as the negative one. The unknown of the simulator for the flow of a source of potential has that direction in its name: `flow(a,c)`, or `flow(c,a)` where `I(c, a)` or `V(c, a) <+` comes first.

Before, a probe of the flow and a contribution agreed on the direction only where the contribution, or a probe in the direction of the contribution, came first. Otherwise the probe was the flow of a branch of its own, one that has no contribution:

- `x = I(c, a); V(a, c) <+ 5.0 * I(a, c) + 3.0 * x;`, the same with `a` and `c` exchanged, and `V(a, c) <+ -2.0 * I(c, a);` had an unknown without an equation: no simulator finds an operating point (ngspice: `singular matrix: check node n1#flow(a,c)`).
- `x = I(c, a); I(a, c) <+ V(a, c) / 2.0;` had `x` at zero, without a message, and so had `V(a, q) <+ 0.25; ... I(q, a)`, the reverse flow of a source of potential whose value has no flow in it, behind the source.

A potential that is read against the direction, `V(c, a)` beside `V(a, c) <+ ...`, was right before and is unchanged, and so is a named branch, which has the direction of its declaration.

Checked in ngspice with KLU and with Sparse and in VACASK, with `-s` and without (`local-probes/ngspice-ver_55/branch-direction`, 224 checks): 16 modules, each 2 ohm from a to c written in another way, with a parameter at 1 and at 0; the flow into a and the potential of a net that carries the flow are compared with 0.5. With the release v24.0.2mob the same run has 76 of 112 checks right: 12 of the 32 runs of each simulator fail, without an operating point or with the flow at zero.

Tests: `branch_direction_unnamed` (the 16 modules, with `-s` and without, the parameter at 1 and at 0: before, 24 differences in 6 of them) and `networks_flow_probes` (240 networks made by the generator of `networks_linear`, with 189 flows that depend on the flow of a source of potential, written in the direction of the source or against it, in front of it or behind it; before, 318 differences).

The derivative operator ddx
===========================
"The operator returns the partial derivative of its first argument with respect to the unknown indicated by the second argument, holding all other unknowns fixed and evaluated at the current operating point. The second argument shall be the potential of a scalar net or port or the flow through a branch, because these are the unknown variables in the system of equations for the analog solver." and "If the expression does not depend explicitly on the unknown, then ddx() returns zero (0)." (Verilog-AMS 2023, 4.5.6)

The second argument:

- `V(n)`, the potential of a node. Every probe that reads the node counts, with its sign: for `vin = V(pin, nin);` the standard's example has `ddx(vin, V(pin))` as 1, `ddx(vin, V(nin))` as -1 and `ddx(vin, V(pout))` as 0.
- `I(br)`, the flow of a named branch, and `I(a, c)` or `I(a)`, the flow of the unnamed branch between two nodes or from a node to the ground. The unnamed forms were an error before (`invalid unknown was supplied to the ddx operator`), under a help text that named `I(a,b)` among the forms that are expected. The standard calls the argument "the branch probe (voltage or current probe) with respect to which the derivative of the expression needs to be computed".
- `V(a, c)`, the potential between two nodes, with the warning L011 (`unknown supplied to the ddx operator is not standard compliant`): the derivative by that one probe, not by a node. `x = V(a, c) * V(a) * V(b);` has `ddx(x, V(a, c))` as `V(a) * V(b)`.
- `$temperature`, which the standard does not have either.
- The reverse of a probe that the module reads too, `ddx(x, V(c, a))` beside `w = V(a, c);`, or `I(c, a)` beside `I(a, c)`: the negative of the derivative by the probe. For `V(c, a)`, and for `V(g, a)` with a ground `g`, the compiler crashed before (`Value is not a parameter`).
- The potential of a net that is declared ground, `ddx(x, V(g))`: zero. That potential is no unknown of the simulator, and nothing depends on it: `V(a, g)` is `V(a)`. The compiler crashed before.
- Refused: `V(br)` of a named branch, the flow into a port `I(<a>)`, and everything that is no probe (a variable, a parameter, a literal, an expression, the value of a function).

The value of `ddx()` is a value like any other. It can be an argument of another `ddx()`, and where it flows into a branch its own derivatives are in the matrix of the simulator, which are derivatives of a derivative. A potential that `$limit` limits stands for the potential: its derivative by a node of its probe is 1 or -1.

For the differentiation the value of `absdelay` or `laplace_nd` does not depend on the potentials: `ddx(absdelay(V(a) * V(a), 1n), V(a))` is zero at the operating point, where the value of the operator is `V(a) * V(a)` (measured in ngspice for the two; a `ddx()` of the value of `ddt` or `idt` is zero there as well, and was not looked at in a transient analysis). The standard has such a remark for implicit equations, "for which the simulator may create internal unknowns; derivatives with respect to these internal unknowns cannot be accessed with ddx()". The values of `transition` and `slew` are differentiated: `ddx(slew(V(a), 1e6) * V(b), V(a))` is `V(b)`.

A value with a noise source in it is differentiated like any other, and the source stays in the derivative: see [A function that reads a value of noise](#a-function-that-reads-a-value-of-noise).

What was wrong before, in the order in which the checks found it:

- A `ddx()` by the minus node of a probe, or by a node that more than one probe reads, had no derivatives of its own. `x = V(a, c) * V(a, c) * V(b); I(b, c) <+ ddx(x, V(c));` had zero in the matrix for each of the three potentials, for V(b) where -2 V(a, c) belongs, and a `ddx()` of such a value was wrong: `x = V(a, c) * V(a, c) * V(a, c);` gave twice the value for `ddx(ddx(x, V(a)), V(c)) + 0.5 * ddx(ddx(x, V(c)), V(c))`. The compiler asked which derivatives the readers of the result need after it had handed the readers over to the new value, and so found none.
- A second derivative through an expression that the compiler differentiates as one piece (a common part of several derivatives) was zero: such a piece is joined to its surroundings by the chain rule for first derivatives only. It is left alone now where a higher derivative of it is needed.
- A third derivative of a product was zero where each factor depends on some of the unknowns only: `x = V(a) * V(a) * V(b) * V(b); I(b, c) <+ ddx(ddx(x, V(a)), V(b));` had zero in the matrix for V(a) where 4 V(b) belongs. Only one way of dividing the unknowns between the two factors was looked at.
- A third derivative lacked terms where it reads a value that was made for another second derivative: `x = exp(V(a) * V(b)); w = ddx(x, V(a)); I(b, c) <+ ddx(w, V(b));` had `V(b) * exp(V(a) * V(b))` in the matrix for V(a) where `V(b) * exp(V(a) * V(b)) * (2 + V(a) * V(b))` belongs.
- The derivative of a limited potential by the plus node of its probe had the wrong sign where the limited probe is the reverse of one that the module reads too: `w = V(a, c); x = $limit(V(c, a), "pnjlim", 0.025, 0.6);` had `ddx(x * x * V(b), V(a))` with the sign of the derivative by V(c).
- The two crashes and the refusal of the flow of an unnamed branch, above.

Measured with the tests below on the compiler before each group of corrections: 458 differences in 17 of the first 40 statements (394 wrong derivatives of a flow, 64 wrong values in 4 statements), and 46 differences in 9 of the 17 statements about the second argument (2 statements with a wrong sign, 3 that crashed the compiler, 4 that were refused).

Three models of `integration_tests` are compiled to other bytes than before, with `-s` and without: HiSIM2, HiSIM_HV and HiSIM_SOTB. The other 106 libraries of the models and the 517 of the probes have the same bytes. The three have `cgsbd = ddx(qge, V(sp));`, by a node that more than one probe reads, and the value is a factor of a charge: `I(BRgpsp) <+ ddt(V(n) * sigrat_s);`. The derivatives of that charge now have the term with the derivative of `sigrat_s`, times the potential of the noise node `n`. Simulated in ngspice with the libraries of the compiler before and after, with KLU and with Sparse, with and without `coign=1 cothrml=1` (a DC sweep of 31 points, AC at 22 frequencies, noise at 19 frequencies, a transient of 520 points): every number of the DC, AC and noise runs is the same in the 15 digits that are written, with the same number of iterations; the numbers of the transient differ by at most 4.3e-8 of their value for HiSIM2, 2.9e-10 for HiSIM_HV, and not at all for HiSIM_SOTB.

In the simulators (`local-probes/ngspice-ver_55/ddx`, 449 checks, ngspice with KLU and with Sparse and VACASK, with `-s` and without): 23 modules, each with the value over a sweep of 13 potentials, the small-signal current for 1 V at each of the three nodes (the entries of the matrix) and, for 17 of them, an operating point that the simulator has to find for a node behind a resistor. With the release v24.0.2mob (which has no `-s`) the same run has 124 of 197 checks right: 4 modules are not built, and in each simulator 6 statements have wrong values, 13 have wrong entries in the matrix, 2 loops have no operating point and 2 end at a potential that does not solve the equation.

Tests: `ddx_potentials` (17 statements), `ddx_statements` (12), `ddx_higher_orders` (11) and `ddx_unknowns` (17), each with `-s` and without and for 8 sets of values of the three unknowns from millivolts to volts. For every statement the value is compared with the derivative that the test computes by the rules of differentiation, the flow with the value, and each entry of the matrix with the difference quotient of the value. In `mir_autodiff`: `ddx_by_a_minus_node_has_a_derivative`, `ddx_by_two_unknowns_has_a_derivative`, `second_derivative_of_a_subgraph`, `third_derivative_of_a_product` and `third_derivative_through_exp`, each of which fails without its correction. The ui test `ddx.va`.

A function that reads a value of noise
======================================
"The noise functions are only active in small-signal noise analyses and return zero (0) otherwise." (Verilog-AMS 2023, 4.6.4) "A small-signal analysis computes the steady-state response of a system which has been linearized about its operating point" (4.6.3) "ddx() provides access to symbolically-computed partial derivatives of expressions in the analog block." (4.5.6)

The standard has no sentence on a `ddx()` of a value with a noise function in it. The compiler takes the three sentences together: in the noise analysis the module is what its statements are, linear about the operating point in the unknowns and in the noise sources.

- `ddx(white_noise(4.0, "n") * V(a), V(a))` is the derivative that the rules of differentiation give, `white_noise(4.0, "n")`. A flow of that value has the noise of the source, and is zero in every other analysis.
- The source itself is no function of an unknown, whatever its power is: `ddx(white_noise(V(a) * V(a), "n"), V(a))` is zero.
- An argument of another function is read at the operating point, where the source is zero: with `x = white_noise(4.0, "n");`, `white_noise(1.0 + x, "m")` is a source of the power 1.0, with nothing of the source "n" in it.
- The potential of a net that carries nothing but noise (see [A product at a node of a noise network](#a-product-at-a-node-of-a-noise-network)) is an unknown like any other for `ddx()`. With `I(q) <+ 2.0 * V(q) + white_noise(1.0, "n"); x = V(q) * V(a);`, `ddx(x, V(q))` is `V(a)`, a value of the operating point, and `ddx(x, V(a))` is `V(q)`, which is zero at the operating point and noise in the noise analysis.

Before, the compiler followed a noise source, and the potential of such a net, through the result of any function as if the function were a sum. A flow that read the source through a function alone had no place in what the compiler keeps for the source, and the compiler stopped (`no entry found for key`); beside another use of the source the part through the function was dropped without a message. For a net of noise the potential was replaced by zero in everything but the flows that are linear in it, also in the argument of a `ddx()` by that potential.

Each module below is 1/3 S from a and 1/5 S from b to the reference node, with a at 0.7 V and b at 0.3 V. The density of the noise of the flow into b, in A^2/Hz, or the value of the variable:

| statements | before | now |
|---|---|---|
| `x = white_noise(4.0, "n") * V(a); I(b) <+ 0.5 * ddx(x, V(a));` | the compiler stops | 1 |
| `x = white_noise(4.0, "n") * V(a); I(b) <+ x + 0.5 * ddx(x, V(a));` | 1.96 | 5.76 |
| `x = white_noise(V(a) * V(a), "n"); I(b) <+ x + ddx(x * V(a), V(a));` | 0.49 | 1.96 |
| `x = white_noise(4.0, "n"); I(b) <+ x + ddx(x * V(a) * V(a), V(a));` | 4 | 23.04 |
| `x = white_noise(4.0, "n"); I(b) <+ white_noise(1.0 + x, "m");` | the compiler stops | 1 |
| `I(q) <+ 2.0 * V(q) + white_noise(1.0, "n"); x = V(q) * V(a); w = ddx(x, V(q)); I(b) <+ x;` | `w` is 0 | `w` is 0.7 |
| the same net, `I(b) <+ x + 0.5 * ddx(x, V(a));` | 0.1225 | 0.36 |
| the same net, `I(b) <+ 0.5 * ddx(x, V(a));` | the compiler stops | 0.0625 |
| `I(br) <+ white_noise(1.0, "n"); x = I(br) * V(a); I(b) <+ x + 0.5 * ddx(x, V(a));` with `br` from a to b | 0.09 | 0.04 |

Now the compiler sorts the instructions that depend on a source, or on such a potential, into those that read it through operations alone, those that read it through a `ddx()`, and those that read it through the result of another function alone. The last are no readers of the source. A source whose derivative flows into a branch, or stands under a `ddt`, gets an unknown of its own (see [An operator in the argument of ddt, and the noise of a source with an unknown of its own](#an-operator-in-the-argument-of-ddt-and-the-noise-of-a-source-with-an-unknown-of-its-own)), and the derivative has that unknown in it like any other. An unknown of noise stays in the equations of the large-signal analysis where a `ddx()` by it reads it, or where the derivative of a value with it flows. A source that a `ddx()` reads for a variable alone gets no unknown for that.

The 112 libraries of the models of `integration_tests` and the 517 of the probes have the same bytes as before.

In the simulators (`local-probes/ngspice-ver_55/noise-readers`, 236 checks, 260 with the three modules of [`$simparam` and `$simparam$str`](#simparam-and-simparamstr); ngspice with KLU and with Sparse and VACASK, with `-s` and without): 27 modules with a held at 0.7 V and b at 0.3 V; the flows through the two sources are read with a current-controlled voltage source each, and the density of their noise at 1 kHz is compared, and in ngspice the value of `w` at the operating point. With the release v24.0.2mob 49 of 94 checks are right: 8 of the 27 modules are not built, and in each simulator 11 have a wrong density (9 of them have no noise at all: that compiler has none for a source with an unknown of its own, see the section named above), and `w` is 0 in the two modules where it is 0.7.

Tests: `noise_readers` (the 27 modules, 30 with those three, with `-s` and without: the flows at the operating point, `w`, the flows for a volt at a and at b, and the densities of the noise of the flows into a and b; without the change 40 of the 54 compiled modules differ: the compiler stops on 10 of the 27, 8 have a wrong density and 2 a wrong `w`; each half of the change, switched off alone, leaves the test failing). `noise_readers_generated`: 480 modules of a generator, each with one to three sources (white and flicker noise with a constant power or one of the operating point, a source times a constant, a net of noise), a value that is a polynomial in the potentials of a and b with the sources as coefficients, a chain of up to three derivatives of it by V(a) or V(b), and flows of the members of the chain; powers from 1e-22 to 2.5e3, factors from 1e-3 to 400, potentials from 5 mV to 25 V. The expected densities are worked out from the polynomial. Without the change 256 of the 480 differ; 3200 modules of 40 seeds were run once and agree.

`$simparam` and `$simparam$str`
==============================
"$simparam() queries the simulator for a real-valued simulation parameter named param_name. The argument param_name is a string value, either a string literal, string parameter, or a string variable. If param_name is known, its value is returned. If param_name is not known, and the optional expression is not supplied, then an error is generated. If the optional expression is supplied, its value is returned if param_name is not known and no error is generated." and "$simparam$str is similar to $simparam. However it is used for returning string-valued simulation parameters." (Verilog-AMS 2023, 9.15)

Three things were not as the standard has them.

**The default.** Where the simulator does not have the parameter, `$simparam("name", expr)` is `expr`. Before, it was the result of a function of the simulator, and such a result has no derivatives: a flow of it was right at the operating point and was missing in the matrix of the simulator, and a `ddx()` of it was zero, which is a wrong value. With a at 0.7 V and b at 0.3 V, in ngspice and in VACASK:

| statements | before | now |
|---|---|---|
| `I(b) <+ $simparam("nosuch", 2.0 * V(a)) * V(b);`, the flow for 1 V at a in an AC analysis | 0 | 0.6 A |
| `x = $simparam("nosuch", V(a) * V(a)); I(b) <+ x + ddx(x, V(a)) * V(b);`, the flow at the operating point | 0.49 A | 0.91 A |
| `I(b) <+ ddt($simparam("nosuch", 1.5e-6 * V(a)));`, the flow for 1 V at a at 1 kHz | 0 | 9.42478e-3 A, 90 degrees ahead |

Where the default is not made of numbers alone, the compiler now asks the simulator twice, with the defaults 0 and 1. The same answer twice means that the simulator has the parameter, and that answer is the value; otherwise the value is that of the default expression, with its derivatives. A default that is a number (`1e-12`, `0`, `-2.0 * 1.5`) costs one question, as before: the models of `integration_tests` have no other kind. A noise source in the default is the noise of the value (see [A function that reads a value of noise](#a-function-that-reads-a-value-of-noise)).

**The name.** A string parameter or a string variable as the name was refused (`type mismatch: expected string literal`), for both functions. Both are taken now: `parameter string name = "gmin";` with `$simparam(name)`, and `t = "tnom";` with `$simparam(t, 27.0)`.

**The value of `$simparam$str`.** Its declaration in the compiler had a real value as the result. `string t; t = $simparam$str("cwd");` was refused (`expected string value but found real value`), and `x = $simparam$str("cwd");` with a real `x` in a flow stopped the compiler ("Both operands to a binary operator are not of the same type"). The function that looks the name up at run time walked the list of the real-valued parameters in place of the list of the string parameters, and returned the name of the parameter in place of its value. The declaration and that function are the same in upstream's branch `mb-experimental`; the release v24.0.2mob takes the form with a literal and has the value in VACASK. Now the result is a string, and the value is looked up in the list of the string parameters.

What a simulator has is its own matter. Both have `gmin`. VACASK has the string parameters `analysis_name`, `analysis_type` and `cwd`. The ngspice of the fork has the six names of Table 9-28 of the standard since its commit f39c27fd9: those three and `module`, `instance` and `path`, which VACASK has not. Before that commit ngspice had none, and a `$simparam$str` ended its analysis with `unknown $simparam_str`. The word for an analysis is that of each simulator: in ngspice `analysis_type` is `op` in an operating point analysis and `ac` in an AC analysis, also at its operating point.

The 112 libraries of the models of `integration_tests` and the 517 of the probes have the same bytes as before. A first version of the change took the integer `0` of `$simparam("gmin",0)` in BSIMBULK for a default that is no number, and that model alone was compiled to other bytes, with two questions in place of one; the comparison of the bytes showed it.

In the simulators (`local-probes/ngspice-ver_55/simparam`, 208 checks, ngspice with KLU and with Sparse and VACASK, with `-s` and without): 16 modules, the flow through a source at b at the operating point and for 1 V at a in an AC analysis. The three with `$simparam$str("cwd")` have the directory of the run as a parameter of the model to compare it with; four with `module`, `instance`, `path` and `analysis_type` are run in ngspice alone. Before ngspice f39c27fd9 the probe had the first 12 modules, with those of `$simparam$str` in VACASK alone (144 checks). With the release v24.0.2mob, 27 of 50 checks of those 12 modules are right: 5 of the 12 modules are not built (a parameter or a variable as the name), and in each simulator 5 modules lack the derivative of the default, one of them with a wrong flow.

Tests: `simparam_default` (23 modules, with `-s` and without, at five operating points from millivolts to 25 V: the flow and the charge at b, and the entries of the matrix against their difference quotients; the simulator of the test has one real parameter and two string parameters). Without the change 28 of the 46 compiled modules differ: 7 of the 23 are not taken, 6 lack derivatives, 1 has a wrong value; with the run-time function alone as it was, 4 differ. `noise_readers` has three modules with noise in a default.

Special characters in strings
=============================
"Certain characters can only be used in a string literal when preceded by an introductory character called an escape character. Table 2-2 lists these characters in the right-hand column, with the escape sequence that represents the character in the left-hand column." (Verilog-AMS 2023, 2.7) The table has `\n` ("New line character"), `\t` ("Tab character"), `\\`, `\"` and `\ddd`, "A character specified in 1–3 octal digits".

- A literal is read once, from its left end. `"C:\\new"` is `C:\new`: the two backslashes are one backslash, and the `n` behind them is a letter. Before, the sequences were replaced one kind after the other, `\n` first: the same literal was `C:\`, a new line and `ew`. `"a\\nb"` printed `a`, a new line and `b`, and `"c\\td"` a tab between `c` and `d`.
- `"\101\102"` is `AB`. With fewer than three digits the sequence ends at the first character that is no octal digit ("If less than three characters are used, the following character shall not be an octal digit"): `"\7x"`. Before, such a sequence stayed as it was written, backslash and digits.
- "Implementations may issue an error if the character represented is greater than \377." The compiler issues none: the value, which has nine bits at most, is the character.
- `"hello\0world"` is `helloworld`: "All "\0" characters in the string literal are ignored (i.e., removed from the string)." (3.3, where "A string shall not contain the special character "\0"."), so `\0`, `\00` and `\000` are no character of the string. Before, the character with the value 0 stayed in the literal: where the compiler knew both strings it compared all of the text, and the compiled module compared the text up to that character, so that `s = "ab\0cd";` was equal neither to `"abcd"` nor to `"ab"` in one place and equal to `"ab"` in another.
- A backslash in front of any other character stays, with that character (`"50\%"`), as before. A backslash at the end of a line leaves the end of the line, as before.

Tests: `escape_sequences_are_read_from_the_left` in `openvaf/syntax/src/ast/expr_ext.rs` (21 literals), `strings_nul_in_a_literal`. In ngspice and VACASK: the line `string|a\nb|AB|c\td` of `local-probes/ngspice-ver_55/file-line/run.py`.

Escaped identifiers
===================
"Escaped identifiers shall start with the backslash character (\\) and end with white space (space, tab, newline, or formfeed). They provide a means of including any of the printable ASCII characters in an identifier", and "Neither the leading backslash character nor the terminating white space is considered to be part of the identifier. Therefore, an escaped identifier \\cpu3 is treated the same as a non-escaped identifier cpu3." (Verilog-AMS 2023, 2.8.1) "A Verilog-AMS HDL keyword preceded by an escape character is not interpreted as a keyword." (2.8.2)

- The name of `` \net+1 `` is `net+1`: that is the name of the node in the descriptor, and what a simulator shows (`n1#net+1` in ngspice). It holds for every name: a net, a parameter, a variable, a branch, an analog function, a block, a module.
- `` \cpu3 `` and `cpu3` are one identifier. A net that is declared as the one is used as the other, and one that is declared as both is declared twice.
- `` \if `` is an identifier with the name `if`. `if` without the backslash stays the keyword.
- A backslash inside the name is a character of it: the name of `` \net1/\net2 `` is `net1/\net2`.

Before, the name was the text without the backslash and without its last character. `` \cpu3 `` was `cpu`, and not `cpu3` ("'cpu' was not found in the current scope"). The nets `` \n1 `` and `` \n2 `` were one net `n` ("multiple discipline declarations for net 'n'"). `` \x `` had a name of no character.

The discipline `` \logic `` of the standard header `disciplines.vams` (`logic` is a keyword) was one of these names: it was `logi` in the table of disciplines that every library has, and is `logic` now. That is the only change in the 629 recorded libraries: compiled with the header changed to `` \logi ``, each has the same bytes as before.

In a module with instances. The compiler writes such a module as one module without instances and reads that text. There an escaped identifier has the white space that ends it wherever another token follows it, and a name that is made of the name of an instance and a name of its module is escaped where one of the two is: the net `` \m+1 `` of the instance `x1` is `` \x1__m+1 ``, with the node `x1__m+1`. So escaped identifiers are the nets at the ports of an instance (`leaf x1(a, \n$1 ), x2(.p(\n$1 ), .n(b));`), a bus with its bits, its parts and in a concatenation (`` \w+ [0] ``, `` \w+ [1:0] ``, `` {a, \w+ [0]} ``), the ports, the nets, the variables and the parameters of an instantiated module, the parameters that an instance sets (`` #(.\g-1 (3m)) ``), the modules and the instances, a net that is not declared, and a port that is left open. A net with the name of a keyword (`` \if ``) is renamed in an instance and the keyword beside it is not. A net with a bracket in its name (`` \a[0] ``) is a net and no bit of a bus.

Before, such a file was not compiled: the name at a port was written without its white space (`I(a, \n$1) <+ ...`: "unexpected token '<+'; expected ','"), and a net that is not declared was refused where its name was escaped.

**A name that is spelled like an element of an array.** `` \arr[0] `` is the identifier `arr[0]`. In the standard that is a name of its own beside an array `arr`: an escaped identifier may hold "any of the printable ASCII characters" (2.8.1, above), `[` and `]` with them. This compiler knows an element of an array variable and of an array parameter by the name of the array and its index, `arr[0]`, so the two cannot both be declared in one scope. A declaration with such a name in the scope of the array (a module, a named block, an analog function) is an error at that declaration, whichever of the two comes first:

```
error: the name 'arr[0]' is spelled like an element of the array 'arr', which is declared in the same scope
  --> m.va:5:20
  |
5 |     parameter real \arr[0]  = 3.0;
  |                    ^^^^^^^^^^^^^^ spelled like an element of 'arr'
6 |     parameter real arr[0:1] = '{1.0, 2.0};
  |                    ---------------------- the array 'arr' is declared here
  |
  = help: an element of an array is known by the name of the array and its index ('arr[0]'), which this name is as well: rename it or the array
```

- It is so for a parameter, a `localparam`, a variable, a net, a branch, a named block, an analog function, an instance, an `aliasparam`, a genvar and an event with the name, beside an array parameter, a `localparam` array and an array variable; with two ranges (`` \arr[0][1] `` beside `arr[0:1][0:1]`), a descending range and an index below zero; and for a variable beside an argument of a function that is an array. It is so as well for an array that has the name itself (`` parameter real \arr[0] [0:1] `` beside `arr[0:1]`) and for an argument of a function beside a local array of it (`` input \fv[0] ; `` beside `real fv[0:1];`), where the error is at the argument. Two arrays whose elements are spelled alike (`` \c[0] [0:1] `` beside `c[0:1][0:1]`) are one error, at the array with the longer name: `the element 'c[0][0]' of the array 'c[0]' is spelled like an element of the array 'c', which is declared in the same scope`.
- Before (compiler `2e31f521`), with the array declared behind it the name was the element, without a word. `` parameter real \arr[0]  = 3.0; `` in front of `parameter real arr[0:1] = '{1.0, 2.0};` compiled: the parameter with the default 3 was not in the compiled module, and a conductance `arr[0] + 10.0 * arr[1] + 100.0 * \arr[0] ` was 121 S where the text says 321 S. A net, a branch or a function with the name was an error about another kind where it was used (`expected a function but found parameter 'arr[0]'`). Where the name was not the first element of an array parameter as it is declared, the compiler stopped (`the elements of arr follow each other`): `` \arr[1] `` in front of `arr[0:1]`, `` \arr[0] `` in front of `arr[1:0]`, `` \arr[0][1] `` in front of `arr[0:1][0:1]`. `` \arr[1] `` in front of `arr[1:0]` compiled, with 121 S for 321 S. With the array declared first it was `'arr[0]' was already declared in this scope`.
- An array with the name itself compiled in front of the other array as two things (6521 S, as the text says) and was `'arr[0]' was already declared in this scope` behind it. Two arrays with like elements compiled in both orders with another value than the text says (2132 S and 6536 S for 6532 S). The argument beside the local array was `'fv' was not found in the current scope` at every line that uses the array.
- A named block, an instance and an `aliasparam` with the name in front of the array compiled before, and so did a genvar in front of an array variable and each kind of name that is declared and not used; an event that is used was an error of another kind (`type mismatch: expected named event but found real parameter ref`). All of them are refused now, as they were behind the array: the rule does not ask whether the name is used.
- The error of the name is reported, and what follows from it is held back. The name stays what its declaration says, and where the module reads or assigns the element with an integer as its index (`arr[0]`) that is the name as well, so that such a line can be wrong for that alone: a net that is read as a value, a parameter that is assigned. An error of an analog block or of a function of the module with the name that marks a piece of text with the name in it is held back while the error of the name stands. A line with the name that is wrong by itself is among them (`arr[0] = 5.0;` for an array parameter: `invalid destination for assignment`), and is reported once the name is another one. An error in another module of the file is reported beside the error of the name. So is an error that marks another piece of such a line: `type mismatch: expected real value but found string literal` at the string that an element of a string array is compared with.
- What is no element is a name of its own, as before: an index outside of the range (`` \arr[2] `` beside `arr[0:1]`), one index where the array has two ranges, and the name in another module than the array.
- In a module with instances the names that the items of an instance get are held against the arrays in the same way, and the error is at the instantiation: see [An array parameter of an instantiated module](#an-array-parameter-of-an-instantiated-module).

**The name and the array in two scopes.** It is the same error where the two are declared in two scopes of which the inner one sees the names of the outer one: a named block and the module or the block around it (the named block of a genvar loop and a block of a block as well), an analog function and its module, a named block of a function and that function or its module. A named block sees every name of the scopes around it. An analog function sees the parameters and the functions of its module, and nothing else of it. The error stands at the declaration in the inner scope, which is the name or the array, and names both scopes:

```
error: the name 'arr[0]' of block 'blk' is spelled like an element of the array 'arr', which is declared in module 'top'
  --> m.va:7:14
  |
5 |     parameter real arr[0:1] = '{1.0, 2.0};
  |                    ---------------------- the array 'arr' is declared here
6 |     analog begin : blk
7 |         real \arr[0] ;
  |              ^^^^^^^ spelled like an element of 'arr'
  |
  = help: an element of an array is known by the name of the array and its index ('arr[0]'), which this name is as well, and block 'blk' sees the names of module 'top': rename it or the array
```

- With the array inside (`` real \v[0] ; `` in the module, `real v[0:1];` in its block) the error is at the array: `the name 'v[0]' of module 'top' is spelled like an element of the array 'v', which is declared in block 'blk'`.
- It does not depend on the order of the two in the text, and it does not ask whether either of them is used.
- Before (compiler `2e31f521`) the two compiled, and inside the inner scope `arr[0]` and `` \arr[0] `` were both what the inner scope declares: 727 S where the text says 721 S with the array outside, 121 S with the name outside. Read outside of the inner scope, both were what the text says. A named block or an argument of a function with the name inside stopped the compiler (`invalid HIR: path BitSelect ... was not resolved`). A net, a branch, a named block, a function or an instance of the module beside an array of a block was an error about another kind at the lines of the block that use it.
- Two scopes of which neither sees the other keep both, with the values that the text says: two named blocks beside each other, two functions, a named block and a function, two modules; and what a function does not see of its module: an array variable beside a name of the function, and a variable, a net, a branch, a named block, an instance, an `aliasparam`, a genvar or an event with the name beside an array of the function.

Not done. A name that is declared nowhere and is used where an array has that element (`` \arr[0] `` in an expression beside `arr[0:1]`) is the element: it reads it, and assigns it. A bit of a bus, an element of a vector branch and one of an array of instances are named in the same way: a declaration with such a name in their scope is `'arr[0]' was already declared in this scope`, as before, and one in a named block of that scope is not reported (a bit of the bus that is read inside of that block is an error about another kind there). A net with the name of a bit of a bus that the module has (`electrical [0:1] w; electrical \w[0] ;`) is refused: "multiple discipline declarations for net 'w[0]'". The bits of a bus whose name begins with a backslash (`` \\w ``) are named without that backslash.

Tests: `an_escaped_identifier_is_its_text_without_the_backslash` in `openvaf/syntax/src/name.rs`, `escaped_nets` (eight modules with `-s` and without: the names of the nodes of the descriptor and the current at every node), `escaped_other_names` (a module, a parameter, a variable, a branch, an analog function and a block with such names), `escaped_at_ports` (fourteen modules with instances) and `escaped_identifiers_keep_their_white_space` in `openvaf/hir/src/elaborate.rs` (the text that is written). For a name that is spelled like an element: `instance_arrays_element_names` (102 modules with `-s`, without and with `-O 0`: the errors of each, with their lines and columns, and four modules that compile with the value that is worked out by hand), `instance_arrays_scope_names` (the name and the array in two scopes: 77 modules with their one error, and nine that compile with their values), `instance_arrays_held_back` (what is held back: five files with their errors), the ui tests `array_element_name_errors.va` (53 errors, each on its line), `array_element_name_scopes.va` (13) and `array_element_name_held.va` (what stays), and with instances `instance_arrays_names_above`, `instance_arrays_block_names` (21 modules that are refused at the instantiation and ten that compile with their values), `instance_names_collisions`, and `the_name_of_an_array_parameter_of_an_instance` and `the_name_of_an_item_of_a_named_block_beside_an_instance` in `hir`. In ngspice with KLU and with Sparse and in VACASK, with `-s` and without: 510 checks in `local-probes/ngspice-ver_55/escaped-names` (16 models without instances and 20 with, among them a name of all 94 printable characters, an instance in an instance in an instance and chains of 8, 64 and 300 instances with such nets between them; 5 connections that are refused). One model is compared in ngspice only: VACASK has one node for two nets whose names differ in the case of their letters only (`Mid` and `mid`, escaped or not), which is not about the compiler.

Integer arithmetic at the edges
===============================
The standard says what an integer operator gives where the result fits in 32 bits. Where it does not, a compiled module did what the processor does, and the compiler, which works constant expressions out itself, did something else or stopped. Both are defined now and agree, whoever works the expression out: the compiler (constants), the set-up of the instance (parameters) or an evaluation (anything else).

- `+`, `-`, `*`, the unary `-` and `abs` wrap around, as two's complement arithmetic does: `2147483647 + 1` is `-2147483648`. A module did that before. A debug build of the compiler stopped on such a constant (a panic in `mir_opt/src/const_eval.rs`).
- `/` and `%` by zero are 0. The standard gives the integer division no value there. In Verilog the result is unknown, and an integer of an analog block has no unknown bits. Before, the compiler stopped on a constant `5 / 0`, also as the value of a parameter (`parameter integer p = 1/0;`), and a division by a parameter or a variable that is 0 stopped the simulator: the processor traps, and ngspice ended with "Floating point exception".
- The smallest integer divided by -1 wraps around to itself, and its remainder is 0. Before, it did what the division by zero did.
- `<<` and `>>` by 32 or more, or by a negative count, leave 0: "Both the << and >> shift operators fill the vacated bit positions with zeroes (0). The right operand is always treated as an unsigned number" (Verilog-AMS 2023, 4.2.11). Before, a module on x86 took the count modulo 32 (`1 << 40` was 256, `-8 >> 40` was 16777215), and a debug build of the compiler stopped on the constant.

A division or a shift by a constant costs nothing more, the checks fold away. With a divisor or a count that the module computes, a division has three comparisons and two selections more and a shift one of each.

Where the compiler needs the value of an expression to build the module (a range, a constant index, a genvar expression, a replication count), an overflow and a division by zero are errors, as they were: `division by zero in a constant expression: 1 / 0`.

**A real that does not fit in an integer.** "Real numbers are converted to integers by rounding the real number to the nearest integer, rather than by truncating it. Implicit conversion takes place when a real number is assigned to an integer. If the fractional part of the real number is exactly 0.5, it shall be rounded away from zero." (Verilog-AMS 2023, 4.2.1.1) An integer holds the values from -2147483648 to 2147483647 (3.2), and the standard has no sentence for a real beyond them. Here such a real is the nearest value that an integer holds, the largest one or the smallest one, and a real that is not a number is 0. That is so wherever a real becomes an integer: where it is assigned to an integer variable, as the default value of an integer parameter, as an integer argument of an analog function, as the count of a repeat statement, and in `$rtoi`, which cuts the fraction off first. It is the same whoever works the value out.

Before, only the compiler did that, with a constant. A module called `lround` of the C library, whose result has 64 bits on Linux x86-64, and kept the lower 32 of them. So the value of an expression depended on whether the compiler could work it out:

| the real | as a constant, and everywhere now | before, as the value of a parameter or of a voltage |
|---|---|---|
| `3e9` | 2147483647 | -1294967296 |
| `-3e9` | -2147483648 | 1294967296 |
| 2147483647.5 | 2147483647 | -2147483648 |
| -2147483648.5 | -2147483648 | 2147483647 |
| 4294967299 (2^32 + 3) | 2147483647 | 3 |
| `1e10` | 2147483647 | 1410065408 |
| `1e30`, +infinity | 2147483647 | 0 |
| `-1e30`, -infinity | -2147483648 | 0 |
| a NaN | 0 | 0 |

A real that fits is converted as before. The conversion is code of the module now: a library has no undefined symbol `lround` any more.

Seven models of `integration_tests` have such a conversion in their code (ASMHEMT, BSIM3, BSIM4, BSIM6, HiSIM2, HiSIMSOTB and PSP103), so their libraries have other bytes. Their numbers are the same: at 60 random operating points each, with node voltages within 0.01 V, 0.3 V, 1 V, 5 V and 60 V, every residual, every entry of the Jacobian and every noise density of the library before and of the library now have the same bits, with `-s` and without.

Tests: `integer_edges` (every case as a constant, with parameters and with a value of the evaluation, with `-s` and without; the three give the same text), the unit test of `mir::arith`. In ngspice: `local-probes/ngspice-ver_55/int-edges/run.py`, 74 checks in an operating point and a transient.

For a real that does not fit: `conversions_out_of_range` (26 reals, 17 of them beyond the range, an infinity or a NaN: each assigned, in `$rtoi` and as the argument of a function, as a constant, with parameters and with a value of the evaluation; the default values of eight integer parameters, six of which depend on another parameter; with `-s` and without) and `conversions_every_real` (the integer of a voltage and its `$rtoi` for 40000 reals: around both ends of the range, at the halves and the reals next to them, and any pattern of 64 bits; `CONVERSION_REALS` in the environment takes more). In ngspice and VACASK: `local-probes/ngspice-ver_55/real-to-integer/run.py`, 220 checks, among them 41 operating points from 0.4 V to 1e30 V and their negatives. The release v24.0.2mob has the conversion as it was: 20 of the 41 operating points are wrong with it in each simulator.

The interpreter of MIR that the tests of the repository use (`mir_interpret`; the compiler does not use it) cut the fraction off where a real becomes an integer (2.75 was 2), and wrote an integer where a real becomes a boolean. It converts as the compiler and a compiled module do now (the unit test `casts_of_a_real`).

`$clog2`, `$rtoi` and `$itor`
=============================
"The system function $clog2 shall return the ceiling of the log base 2 of the argument (the log rounded up to an integer value). $clog2 is defined more completely in IEEE Std 1364-2005 Verilog HDL." (Verilog-AMS 2023, 9.14). "Verilog AMS HDL extends the conversion functions defined in IEEE Std 1364 Verilog so that $bitstoreal and $realtobits,$rtoi and $itor can be used in the analog context." (9.11). What IEEE Std 1364-2005 adds is given here in my words, its text was not at hand: the argument of `$clog2` is taken as an unsigned value and `$clog2(0)` is 0 (17.11); `$rtoi` cuts the fraction of a real off, `$itor` is the real of an integer (17.8).

- `$clog2(n)` takes one integer and returns an integer: 0 for 0 and for 1, 1 for 2, 2 for 3 and 4, 3 for 5 to 8, 10 for 1024, 11 for 1025, 31 for 2147483647. A negative argument is read as its 32 bits: `$clog2(-1)` is 32. Before, the function asked for two arguments (`$clog2(8)` was "invalid argument count: expected 2 arguments but found 1"), `$clog2(8, 0)` was 4, one more than the logarithm for every power of two, and with an argument that the module computes the compiler stopped (the code it generated did not pass the check of LLVM).
- `$rtoi(x)` takes one real and returns the integer without the fraction: `$rtoi(2.75)` is 2 and `$rtoi(-2.75)` is -2. The assignment of a real to an integer rounds: `k = 2.75;` is 3. Every real whose integer part fits in 32 bits gives that part, also `2147483647.5` and `-2147483648.5`. A real beyond that is the largest or the smallest integer, and a NaN is 0 (see [Integer arithmetic at the edges](#integer-arithmetic-at-the-edges)): `$rtoi(3e9)` is 2147483647, also where `3e9` is the value of a parameter or of a voltage, where it was -1294967296.
- `$itor(n)` takes one integer and returns the real of the same value. It is what an integer becomes where a real is expected; written out, `$itor(n) / 2` is the real division.
- The three are functions of their argument only: no state, no derivative (the result does not change with a small change of a voltage), and they are allowed in the expression of an event (`@(cross(V(a) - $itor(n)))`).
- A real argument of `$clog2` or `$itor` and more or fewer arguments than one are errors, as for every function of one integer.

A value is the same whether the compiler works it out (constants), the set-up of an instance (parameters) or an evaluation.

Not supported: `$realtobits` and `$bitstoreal`, whose value has 64 bits where the integer of an analog block has 32. `$realtime` is not supported either; the standard no longer has it in an analog block: "This version of the LRM deprecates using $realtime in the analog context." (9.10). `$abstime` is the time.

Tests: `clog2_rtoi_itor` (12 values of `$clog2`, 8 of `$rtoi` and 2 of `$itor`, each as a constant, with parameters and with a value of the evaluation, with `-s` and without), the unit test of `mir::arith::clog2`, the ui test `clog2_rtoi_itor.va` (11 errors, each on its line). In ngspice: `local-probes/ngspice-ver_55/conversion/run.py`, 228 checks: 81 operating points up to both ends of the integer range and two ramps, one of 10 V and one of 4.2e9 V, every printed line checked against the values worked out in Python.

Statements that are never reached
=================================
An analog operator may stand under a condition that does not change: "Analog operators shall not be used inside conditional (if, case, or ?:) statements unless the conditional expression controlling the statement consists of terms which can not change their value during the course of a simulation" (Verilog-AMS 2023, 4.5.15). A condition that the compiler can work out, as in `if (0) x = idt(y);`, the `else` of `if (1)` or the unused item of `case (1)`, leaves a statement that is never reached. Models have such statements where a macro switches a part of them off.

A statement that is never reached changes nothing of the equations and of the events: the module has the unknowns, the matrix entries, the delays and the events table of the module without the statement, and its results are the same, digit for digit.

- The operators with an unknown of their own (`idt`, `idtmod`, `laplace_*`, `absdelay`) get no unknown for a statement that is never reached, and a delay gets no entry in the table of delays. Before, the unknown stayed without an equation, an empty row and column of the matrix: for a never-reached delay ngspice reported a singular matrix, and for a never-reached integrator or filter in front of a live operator it returned a wrong result without a message (the integral of a ramp from 0 V to 1 V over 1 s read 0.0043 V·s in place of 0.5 V·s; a live delay behind a never-reached filter returned 0).
- A never-reached `idt`, `idtmod` or `$limit`, and with `-s` a never-reached `@(initial_step)` or `@(final_step)`, stopped the compiler ("called `Option::unwrap()` on a `None` value"). They compile.
- A never-reached event control (`if (0) begin @(cross(V(in))) x = 1; end`, also with `above`, `timer`, `absdelta`, a named event or a list of events) has no entry in the events table and no storage in the instance. A condition that is such a constant is where the standard allows an event function under a condition at all: "it shall not be used inside an if, case, casex, or casez statement unless the conditional expression is a genvar expression" (Verilog-AMS 2023, 5.10.3.1, of `cross()`). Before, the entry stayed: the simulator monitored an event whose arguments were all 0 and whose statement never ran, so a transient in ngspice had other time points than that of the module without the statement, and ngspice, which does not load a module with `absdelta`, refused one whose `absdelta` could never run. The library of a module with such statements now has the bytes of the library of the module without them (unless the event control also names a global event, which leaves its flag, see below).
- A condition on a parameter (`if (p) x = idt(y);`) is not such a case and is what it was: the statement has its unknown, and the simulator removes it for an instance whose parameter switches the statement off. An event control under such a condition keeps its entry; its arguments are stored as 0 in an evaluation that does not reach it. A `localparam` is a parameter here: the compiler does not work out its value, so `if (lp) begin @(cross(V(in))) x = 1; end` keeps its entry also when `lp` is 0.

What a never-reached statement still leaves is storage and flags, which the description of a module takes from the source:

- a few unused bytes in each instance for a delay (its delay time) and for an `idt` with a reset (its stored values), and for the latter the flag that the module has hidden state;
- a state for a `$limit` on a branch that no live `$limit` uses;
- the flag that the module waits for `@(initial_step)` or `@(final_step)`: the simulator signals the step, and no statement runs.

Checked in ngspice with and without `-s`, at two time scales (a ramp of 1 s and of 1 µs) and two tolerances (`reltol` 1e-3 and 1e-6), with the statement in front of and behind the live ones: 31 cases. Before the change 26 of them failed in one of their forms: the compiler stopped on 17, ngspice reported a singular matrix for 6 and returned wrong values for 7 (some cases fail in one way with the statement in front and in another with it behind). The other 5 are a never-reached filter alone and the four that a parameter switches. With the event controls there are 52 cases, 18 of them a never-reached event control (alone, in a list, beside live operators and live event controls, a named event that such a statement waits for or triggers): all pass, and for each of the 18 the library is byte for byte that of the module without the statement.

Compiler directives
===================
"The following compiler directives are supported" (Verilog-AMS 2023, 10.1) lists 23 of them. The directives of macros, conditions and files work as they did: `` `define ``, `` `undef ``, `` `ifdef ``, `` `ifndef ``, `` `else ``, `` `elsif ``, `` `endif ``, `` `include ``. Of the others, each was "macro '`timescale' has not been declared" before, and `` `resetall `` a warning. A file that is written for more than one tool has them, and no longer has to be edited:

- `` `timescale 1ns / 1ps ``, `` `celldefine `` and `` `endcelldefine ``, `` `default_nettype none ``, `` `default_discipline [discipline [qualifier]] ``, `` `unconnected_drive pull1 `` and `` `nounconnected_drive ``, `` `pragma name ... ``, `` `line 3 "file.va" 1 ``, `` `begin_keywords "VAMS-2023" `` and `` `end_keywords ``, `` `resetall `` are read and change nothing, but for the one thing that `` `resetall `` has to set back, the default transition time. The time unit of digital delays, cells, the type of implicit nets, the discipline of discrete signals ("applied by discipline resolution ... to all discrete signals without a discipline declaration", 10.2) and the drive of unconnected ports have no meaning for a module that has an analog block only. A message names the real file and line whatever `` `line `` says, and the reserved words are those of this compiler whatever the version of `` `begin_keywords `` is.
- The arguments of such a directive are what follows on its line, and they are checked: `` `timescale 2ns / 1ps `` is "invalid arguments of `timescale: expected a time unit and a time precision, as in `timescale 1ns / 1ps". So is anything else on the line (`` `timescale 1ns / 1ps module m; ``): a line that is not the directive is not dropped without a word. A macro among the arguments is taken as it is. A version of `` `begin_keywords `` that the standard does not list (it lists "1364-1995", "1364-2001", "1364-2005", "VAMS-2.3" and "VAMS-2023") is a warning.
- In the text of a macro such a directive has no effect either and leaves nothing: `` `define HEADER `timescale 1ns / 1ps ``.
- `` `default_transition 1n `` is the one of them that changes an analog block: the rise and fall time of a `transition()` that has none (10.3). See [The default transition time](#the-default-transition-time). Before, the directive was read and a warning said that it is not supported.
- `` `__FILE__ `` and `` `__LINE__ `` (10.7) are the name of the file and the number of the line. See [`__FILE__` and `__LINE__`](#__file__-and-__line__). Before, each was "macro '`__LINE__' has not been declared".
- The name of a compiler directive cannot be the name of a macro: `` `define line(x) x `` is "`line is a compiler directive: it cannot be the name of a macro". IEEE Std 1364-2005 (19.3.1) has the directives as macro names that are taken; its text was not at hand, this is not a quotation. Before, such a macro could be defined and, for the directives that the compiler did not know, called.
- `__VAMS_ENABLE__` is defined, as the standard asks ("This macro shall always be defined during the parsing of Verilog-AMS source text", 10.5), beside `__OPENVAF__`, `__VAMS__` and `__VAMS_COMPACT_MODELING__`. `` `undef `` of a macro whose name begins with `__VAMS_` does nothing: "The `undef compiler directive shall have no effect on predefined Verilog-AMS macros" (10.4).

A macro without formal arguments keeps the list that follows its call. With `` `define FUNC max ``, `` `FUNC(a, b) `` is `max(a, b)`. Before, the commas of the list were lost (`max(a b)`: "unexpected token real number; expected ','"), and an empty list as a whole (`` `FUNC() `` was `max`). A list with one element was right, which is why a macro that names a function of one argument worked.

The text that leaves the preprocessor reads as the tokens that leave it. A file with an instantiation is read a second time from that text, and `--expand` prints it. Two tokens that stand side by side in the file do. The others are the ends of what a macro left: the text of a macro and what follows its call (`` x`N ``), the texts of two macros (`` `T`N ``), an argument and the text around it, what is left of a call without a text (`` 1`NONE(q)2 ``). Where two such tokens would read as something else, the preprocessor makes a blank between them:

- `1` and `2` (`12`), a name and a number (`x2`), two names, `1` and `.5`,
- `<` and `=` (`<=`), `&` and `&`, `|` and `|`, `=` and `=`, `!` and `=`, `-` and `>`, `*` and `*`, `(` and `*`, `*` and `)`,
- `/` and `/` or `*`, which begin a comment,
- an escaped identifier and anything, since it ends at a blank only (`` `define ESC \esc+ ``).

Behind a comment to the end of the line that ends the text of a macro (`` `define VT 0.025 // volts ``) it makes a newline, unless one follows: `` `VT*2 `` is `0.025 // volts`, a newline, `*2`. No blank is made where none is needed: `` `T+`N `` is `1+2`. The tokens themselves are what they were; only a file with an instantiation and the output of `--expand` change. Before, 46 of the 63 cases of the test read as other tokens.

A file whose last line is a comment to the end of the line and has no newline (`endmodule // the end`) is compiled. Before, the compiler did not come back from it: the lexer read the comment on behind the end of the text, where no character is left to go on with. The same held for an included file that ends that way, for `` `endif // NAME `` and for `` `define LAST 1 // the last `` as the last line of a file. Of 25 ends of a file without a newline, 12 did not end in either mode (measured with a limit of 12 s each); all 25 now end, 21 with a library and 4 with the message of what is not closed.

Three sources that the compiler did not come back from are errors now:

- `` `ifdef ``, `` `else ``, `` `elsif ``, `` `endif ``, `` `include `` or `` `undef `` in the text of a macro (`` `define FIN `endif ``): "the compiler directive `endif cannot be part of the text of a macro". Before, the compiler filled the memory of the machine with one message until the system stopped it.
- A macro whose text calls the macro again, itself or by way of other macros (`` `define A `A ``), where it is used: "macro '`A' was called recursively". Before, the compiler stopped with a full stack. A macro in an argument of its own call (`` `MAX(`MAX(a, b), c) ``) is no recursion.
- Files that include one another more than 100 deep, which a file that includes itself does: "files are included more than 100 deep". Before, a full stack as well.

Tests: in `openvaf/preprocessor/src/tests.rs` `ignored_directives`, `directive_arguments` (20 lines that are refused, 16 that are accepted, the two warnings), `directive_in_macro`, `macro_recursion`, `include_depth`, `macro_named_like_directive`, `undef_of_predefined_macro`, `macro_without_arguments_keeps_the_list`, `blanks_behind_macros_are_kept`, `tokens_that_touch_are_kept_apart` (63 pairs and runs of tokens that are read again, the texts with and without a made blank, five texts that end in a comment, the place of a `` `default_transition `` behind made blanks); `line_comment_at_the_end` in `openvaf/lexer/src/tests.rs`; `tokens_of_a_flattened_file_do_not_touch` in `openvaf/hir/src/elaborate.rs`; the ui tests `directives.va` (no message), `directives_errors.va`, `preprocessor_errors.va` and `include_self.va`. In ngspice: `local-probes/ngspice-ver_55/directives/run.py`, every case with `-s` and without, and the module with all the directives around it in an operating point; `local-probes/ngspice-ver_55/expanded-text/run.py`, 142 checks: the 25 ends of a file and a module whose macros leave tokens side by side, alone and with two instances, by its currents.

The default transition time
===========================
"This directive specifies the default value for rise and fall time for the transition filter (see 4.5.8)." (Verilog-AMS 2023, 10.3)

```verilog
`default_transition 1n

module buffer(in, out);
    input in;
    output out;
    electrical in, out;
    // rises and falls in 1 ns
    analog V(out) <+ transition(V(in) > 0.5 ? 1.0 : 0.0);
endmodule
```

Which filters get the time: "If neither rise_time nor fall_time are specified or are equal to zero (0.0), the rise and fall time default to the value defined by `default_transition." (4.5.8) That is

- `transition(x)` and `transition(x, td)`, which have neither time,
- `transition(x, td, tr, tf)` where `tr` and `tf` are both zero in the evaluation, whatever they are written as: a parameter that is 0, an expression. A negative time counts as zero, as it did before ("td, rise_time, fall_time, and time_tol are optional, but if specified shall be non-negative"),
- `transition(x, td, tr)` where `tr` is zero: the fall time is the rise time there ("If only a positive rise_time value is specified, the simulator uses it for both rise and fall times").

A filter with one time that is not zero is as it is written: `transition(x, 0, 0, 5n)` falls in 5 ns and rises in the time of the simulator.

Which directive a filter follows: "For all transition filters which follow this directive and do not have rise time and fall time arguments specified, transition_time is used as the default rise and fall time values. If another `default_transition directive is encountered in the subsequent source description, the transition filters following the newly encountered directive derive their default rise and fall times from the transition time value of the newly encountered directive." The directive "can be used only outside of module definitions", so that all the filters of a module follow the one in front of the module. "The scope of this directive is similar to the scope of the `define compiler directive": the directive of an included file holds behind the `` `include ``, and a directive behind a condition that does not hold (`` `ifdef ``) is not there.

Without a directive nothing changes: "If a `default_transition directive is not used in the description, transition_time is controlled by the simulator." The compiler hands a time of zero to the simulator, as before (ngspice and VACASK ramp in 1 ps then). The same holds

- behind `` `default_transition 0 ``: a time of zero is the one that the directive replaces,
- behind `` `resetall ``, which sets the compiler directives back to their defaults (IEEE Std 1364; its text was not at hand, this is not a quotation),
- without `-s`, where `transition()` is its input and has no times.

The time: "transition_time ::= constant_expression", "transition_time is a real value." It is what follows the directive on its line: a number (`1n`, `2.5e-9`, `3`), or an expression of numbers with `+`, `-`, `*`, `/` and parentheses, in which macros are expanded (`` `default_transition 2 * `HALF ``). The value is that of the same literal in an analog block, to the last bit. The directive stands outside of every module, so no parameter can be part of the time.

What is refused:

- a time that is no such expression, that is negative or not finite, and no time at all: "invalid arguments of `default_transition: expected a transition time that is not negative, as in `default_transition 1n",
- the directive inside of a module: "the compiler directive `default_transition can be used only outside of module definitions",
- the directive in the text of a macro (`` `define DT `default_transition 1n ``): "the compiler directive `default_transition cannot be part of the text of a macro". The other directives without a meaning for an analog block leave nothing there; this one would hold from the place where the macro is called, which no reader of the file can see.

A file with instantiations is compiled as one module for each module of the file, with the modules that it has instances of inside (see [Instantiations](#instantiations-port-connections-and-the-messages-of-a-file-that-has-one)). Each such module follows the directive in front of it, and the filters of its instances with it. Where an instantiated module follows another time than the module that has the instance, and has a filter that can get that time, the file is refused:

```
error: module 'leaf' has a transition filter without a rise time and follows `default_transition 1e-9; module 'top', which has an instance of it, follows `default_transition 5e-9: put both modules behind the same `default_transition, or write the rise time of the transition filters of 'leaf' as a positive number
```

A filter whose rise or fall time is written as a positive number (`transition(x, 0, 1n)`) never gets the time of a directive, and a module with such filters only can be instantiated under any directive. This is a limit of the compiler and not of the standard, which gives each filter the directive in front of it.

The Z-transform filters name the directive too (`zi_nd` and the others, 4.5.12: "the transition time is taken to be one (1) unit of time (as defined by the `default_transition compiler directive)"); the compiler does not have them.

Tests: `default_transition` in `openvaf/preprocessor/src/tests.rs` (the time by its place, 15 forms of it, macros, an included file, `` `resetall ``, 11 times that are refused, the directive inside a module and behind a condition), `default_transition_of_a_flattened_file` and `default_transition_times_of_a_hierarchy_differ` in `openvaf/hir/src/elaborate.rs`, `default_transition` in `openvaf/openvaf/tests/integration.rs` (the times that the model hands to the simulator, against the same module with the times written); the ui tests `directives.va` (no message) and `directives_errors.va` (the six that are refused). In ngspice and VACASK: `local-probes/ngspice-ver_55/default-transition/run.py`, with times from 1 ps to 20 ms; the measured rise and fall times are within 7e-14 of the time of the standard, and the wave of each file is byte for byte that of the file with the times written.

`__FILE__` and `__LINE__`
=======================
"`__FILE__ expands to the name of the current input file, in the form of a string literal." "`__LINE__ expands to the current input line number, in the form of a simple decimal number." (Verilog-AMS 2023, 10.7)

```verilog
`define CHECK(cond) if (!(cond)) $strobe("%s:%d: %m: cond is not kept", `__FILE__, `__LINE__)

module res(a, b);
    inout a, b;
    electrical a, b;
    parameter real r = 1k;
    analog begin
        `CHECK(r > 0);        // prints /models/res.va:8: ...
        I(a, b) <+ V(a, b) / r;
    end
endmodule
```

- The name: "This is the path by which a tool opened the file, not the short name specified in `include or as a tool’s input file name argument. The format of this path name may be implementation dependent." It is the path that the messages of the compiler name: the absolute path of the file. It is a string like any other, so it is part of the library that is made: two machines with the model in different directories make different libraries from a model that uses `` `__FILE__ ``. A backslash or a quote in the path is written with its escape sequence.
- The number is that of the line on which `` `__LINE__ `` stands, counted from 1. A line that ends in a backslash and a comment over several lines count as the lines that they are.
- In an included file both are those of that file: "An `include directive changes the expansions of `__FILE__ and `__LINE__ to correspond to the included file. At the end of that file, when processing resumes on the input file that contained the `include directive, the expansions of `__FILE__ and `__LINE__ revert to the values they had before the `include (but `__LINE__ is then incremented by one as processing moves to the line after the `include)."
- In the text of a macro both are those of the place where the macro is called, as in the example: the text of a macro is no input line. With calls inside of calls it is the outermost call in the file that is read. An argument of a call has its own line: in a call over several lines, `` `__LINE__ `` in the argument on the third line is the third line. The standard does not say this in so many words; it is what its example needs, and what a C compiler does with `__LINE__`.
- "A `line directive (as defined in IEEE Std 1364 Verilog) changes `__LINE__ and may change `__FILE__ as well." `` `line 500 "generated/from.va" 1 `` makes the line behind it line 500 of `generated/from.va`, up to the end of the file that it stands in. The messages of the compiler keep the file and the line that the text really has.
- `` `ifdef __FILE__ `` and `` `ifdef __LINE__ `` are true. Neither can be defined or undefined: `` `define __LINE__ 3 `` is "`__LINE__ is a compiler directive: it cannot be the name of a macro".
- A list behind one of them is none of it and stays: `` `__LINE__(x) `` is the number and `(x)`.
- In a file with an instantiation both are those of the file as it was written, not of the text that the modules are flattened to.
- Each is a literal where it stands: `` `__LINE__ `` can be the default of a parameter, a bound of a range, a factor; `` `__FILE__ `` the default of a string parameter or an argument of `$strobe`. A message about one of them points at the place where it is written.

Tests: `file_and_line` in `openvaf/preprocessor/src/tests.rs` (the kind and the text of each, lines behind comments, continuations and conditions, two files deep, macro texts and arguments, `` `line ``, `` `ifdef ``, `` `undef ``, a list), `file_and_line_of_a_flattened_file` in `openvaf/hir/src/elaborate.rs`, `display_file_and_line` in `openvaf/openvaf/tests/integration.rs` (what a module prints and the current that a line number scales, with `-s` and without), the ui tests `file_line.va` (no message) and `file_line_errors.va` (4 errors, each on its line). In ngspice and VACASK: `local-probes/ngspice-ver_55/file-line/run.py`, 46 checks: a module that prints where it is in the file, in an included file, in a macro and behind `` `line ``; the same with two instances; `` `__LINE__ `` on each of 3000 lines as the terms of one sum.

Random generators
=================
The Verilog specification IEEE-1364 specifies the random generator and the corresponding code for generating the distributions provided by Verilog/Verilog-AMS. This generator uses a 32-bit state and is not very good (just like other 32-bit state random generators). Furthermore, the approach for generating other distributions from the basic uniform random generator is quite inefficient in IEEE-1364. OpenVAF tries to improve this to some extent by mixing the resulting values, avoiding the skipping of certain combinations, and introducing better algorithms for generating other distributions. The improved generators are used by default. If you want the old IEEE-1364 generators, pass the `--ieee1364` command line option. 
