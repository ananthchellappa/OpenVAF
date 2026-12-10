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
- `laplace_nd`, `laplace_np`, `laplace_zd`, and `laplace_zp`
- module instantiation (via flattening)
- `$discontinuity`
- monitored events `cross()`, `above()`, `timer()`, and `absdelta()`, and lists of events (see [Monitored events](#monitored-events))
- named events: `event a;`, `-> a;`, `@(a)` (see [Named events](#named-events))

Verilog-A constructs that introduce hidden state
-------------------------------------------------------
Hidden state is persistent for all NR iterations of the same timepoint. 
- `initial_step` and `final_step` global events
- `slew()`
- `last_crossing()`
- `transition()`
- `$random` and `$arandom` (`type` argument for `$arandom` not supported yet)
- `$dist_*` and `$rdist_*` family (`type` argument not supported yet)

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

To compile a device with hidden state support the command line option `-s` (`--hidden-state`) must be given. To inspect the list of hidden states of a model after the compilation is finished, pass the `--dump-hs` command line option. For Verilog-A constructs that introduce hidden state to work properly you must compile with `-s` and use a simulator that properly supports it (VACASK at this point). 

See the tests and demos in VACASK to find out more. 

Monitored events
================
The event functions `cross()`, `above()`, `timer()`, and `absdelta()` are accepted in event expressions, alone or in a list separated by `or` or `,`, also together with `initial_step` and `final_step`:
```verilog
@(cross(V(clk) - vth, +1, ttol)) held = V(in);
@(initial_step or timer(0, period)) n = n + 1;
```
The compiler describes a monitored event, the simulator schedules it. The compiled module does not detect events and does not control the timestep, so a simulator is free in how it finds a crossing and places the timepoint, and can change that without the models being compiled again.

Every call of an event function is one entry (`OsdiEvent`) of the events table in the descriptor (`event_count`, `events`), in the order of the source:
- `kind` is the event function (`EVENT_CROSS`, `EVENT_ABOVE`, `EVENT_TIMER`, `EVENT_ABSDELTA`). A named event that is waited for is an entry of the same table with the kind `EVENT_NAMED`, see [Named events](#named-events).
- `args_offset` is the offset of `num_args` doubles in the instance data. Every `eval()` stores the arguments of the event function there, in the order of the Verilog-AMS LRM. `num_args` is the number of argument slots of the kind (cross 5, above 4, timer 4, absdelta 5), whatever the call gives. Bit i of `args_given` is set if argument i was given in the source. An argument that was not given is stored as 0 and the simulator applies the default of the LRM. A null argument is an argument that was not given: its bit in `args_given` is clear, its slot holds 0 and is not read.
- `trigger_offset` is the offset of an integer in the instance data that only the simulator writes. `eval()` executes the statement of an event control if the trigger of one of its events is nonzero (or one of its global events is active).

The simulator decides when an event occurs: it detects it, places a timepoint within the tolerances, sets the trigger for the evaluations of that timepoint, and clears it afterwards. It must clear the triggers before the first evaluation and should keep them unchanged during the NR iterations of a timepoint. It may set a trigger while it solves the timepoint or only for one more evaluation of the solved timepoint before `accept()`.

A simulator that schedules the events of the table sets `SCHEDULES_EVENTS` in `OsdiSimInfo.flags` of every `eval()`. A module with at least one event that is evaluated without it reports this through `osdi_log` at `LOG_LVL_WARN`, once per module (not once per instance, also if instances are evaluated in parallel; once for as long as the library is loaded). The message contains the module name and the words `does not schedule`:
```
module 'old_cmp': this simulator does not schedule monitored events (cross, above, timer, absdelta, named events); the statements they guard never run
```
The module then goes on as before (triggers clear, statements do not run). It is a warning, not an error: a `@(cross(...)) ;` that only asks for a timepoint is still a usable model without it. A simulator that never sets unknown flag bits gets the warning with no change on its side (ngspice 45.2, ngspice 54 and VACASK 0.3.4 print it). A simulator that sets the flag but does not schedule the events of some kind must not simulate a module that uses that kind, because its events would never occur.

Monitored events do not need hidden state and work with and without `-s`. Without `-s` a variable assigned in the statement of an event is not kept for the next evaluation and global events are always active, but an event with an empty statement still asks the simulator for a timepoint.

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
- Each named event that some statement waits for is one entry of the events table, where its first `@` stands in the source: `kind` is `EVENT_NAMED` (4), `num_args` is 1, `args_given` is 1, and it has the usual trigger. All `@(a)` of the module share the one entry and its trigger.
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
- A module with such loops can be instantiated in another module. A bit of a bus port that a genvar or a constant expression selects (`n[i+1]`, ``n[`W-1]``) is the bit of the bus that the instance connects to the port, as a bit that an integer literal selects is: of a whole bus, of a part of a bus in either direction (`line x1(p, q[5:3]);`), or the one net that stands for all bits (`line x1(p, g);`). The exception is a bus port that an instance leaves open: there a bit is selected by an integer literal only, and any other index is an error that names the port and the instance.
- One loop makes at most 10 000 passes. The passes of a loop that stands in another loop are counted over all passes of the outer loop. The compiler counts the passes before it compiles one, so a loop that is too long is refused at once.
- Errors, each naming the genvar and the cause: an assignment to a genvar anywhere but in the head of its loop; a genvar that is read outside a loop on it; a head that starts one genvar and steps another; nested loops on the same genvar; a value of the genvar that comes a second time (such a loop would not end); more than 10 000 passes of one loop.
- A `for` on an integer variable is what it was: a loop at run time, and an analog operator or an event function in it is an error.
- `genvar` is the reserved word it was. It starts a declaration only as a module item in front of a name.

Not supported: `generate` regions, loop and conditional generate constructs, arrays of parameters, parameters in the bounds of a loop or in the range of a bus. The range of an array variable, the range of an array of instances and the bit index in a `branch` declaration take integer literals only. In an instance that leaves a bus port open, a bit of that port is selected by an integer literal only (the instance is flattened as text before loops are unrolled, and an open port has no bus behind it).

`-D NAME=VALUE` on the command line gives the macro `NAME` the text `VALUE`, as `` `define NAME VALUE `` in front of the source does; `-D NAME` defines a macro without a text. A source that guards its default with `` `ifndef NAME `` keeps the value of the command line.

Random generators
=================
The Verilog specification IEEE-1364 specifies the random generator and the corresponding code for generating the distributions provided by Verilog/Verilog-AMS. This generator uses a 32-bit state and is not very good (just like other 32-bit state random generators). Furthermore, the approach for generating other distributions from the basic uniform random generator is quite inefficient in IEEE-1364. OpenVAF tries to improve this to some extent by mixing the resulting values, avoiding the skipping of certain combinations, and introducing better algorithms for generating other distributions. The improved generators are used by default. If you want the old IEEE-1364 generators, pass the `--ieee1364` command line option. 
