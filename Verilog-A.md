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
- bus-style net declarations (works only with constant indexing), e.g. 
  `input [0:3] d;`
- `laplace_nd`, `laplace_np`, `laplace_zd`, and `laplace_zp`
- module instantiation (via flattening)
- `$discontinuity`
- monitored events `cross()`, `above()`, `timer()`, and `absdelta()`, and lists of events (see [Monitored events](#monitored-events))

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
- `kind` is the event function (`EVENT_CROSS`, `EVENT_ABOVE`, `EVENT_TIMER`, `EVENT_ABSDELTA`).
- `args_offset` is the offset of `num_args` doubles in the instance data. Every `eval()` stores the arguments of the event function there, in the order of the Verilog-AMS LRM. `num_args` is the number of argument slots of the kind (cross 5, above 4, timer 4, absdelta 5), whatever the call gives. Bit i of `args_given` is set if argument i was given in the source. An argument that was not given is stored as 0 and the simulator applies the default of the LRM. A null argument is an argument that was not given: its bit in `args_given` is clear, its slot holds 0 and is not read.
- `trigger_offset` is the offset of an integer in the instance data that only the simulator writes. `eval()` executes the statement of an event control if the trigger of one of its events is nonzero (or one of its global events is active).

The simulator decides when an event occurs: it detects it, places a timepoint within the tolerances, sets the trigger for the evaluations of that timepoint, and clears it afterwards. It must clear the triggers before the first evaluation and should keep them unchanged during the NR iterations of a timepoint. It may set a trigger while it solves the timepoint or only for one more evaluation of the solved timepoint before `accept()`.

A simulator that schedules the events of the table sets `SCHEDULES_EVENTS` in `OsdiSimInfo.flags` of every `eval()`. A module with at least one event that is evaluated without it reports this through `osdi_log` at `LOG_LVL_WARN`, once per module (not once per instance, also if instances are evaluated in parallel; once for as long as the library is loaded). The message contains the module name and the words `does not schedule`:
```
module 'old_cmp': this simulator does not schedule monitored events (cross, above, timer, absdelta, named events); the statements they guard never run
```
The module then goes on as before (triggers clear, statements do not run). It is a warning, not an error: a `@(cross(...)) ;` that only asks for a timepoint is still a usable model without it. A simulator that never sets unknown flag bits gets the warning with no change on its side (ngspice 45.2, ngspice 54 and VACASK 0.3.4 print it). A simulator that sets the flag but does not schedule the events of some kind must not simulate a module that uses that kind, because its events would never occur.

Monitored events do not need hidden state and work with and without `-s`. Without `-s` a variable assigned in the statement of an event is not kept for the next evaluation and global events are always active, but an event with an empty statement still asks the simulator for a timepoint.

Like an analog operator, an event function must be reached in every evaluation: it is not allowed under a condition that is not constant nor in the statement of another event. Named events are not supported.

An optional argument before `enable` may be a null argument (two adjacent commas, Verilog-AMS LRM 2.4 Syntax 5-13). It stands for the default:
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
Only these positions of these four functions take a null argument. A null argument anywhere else (the first argument, `delta`, `enable`, an argument of any other function or system task) is an error that names the function and the position. Null arguments after the last argument that is given mean the same as leaving them off: `cross(e, , )` gives the table entry of `cross(e)`. A list with more positions than the function has arguments is an error of the argument count. For the simulator a null argument is an argument that was not given: the default.

One comma behind the last argument of a call that is not one of these four functions (`pow(x, 2, )`) is not a null argument. It is ignored, as it was before null arguments were supported.

`above()` occurs in a transient when its expression crosses zero from below, and the time point is placed as for `cross()`. Unlike `cross()` it also occurs where no time passes (Verilog-AMS LRM 5.10.3.2): in an operating point if the expression is positive there, and at a point of a DC sweep if it has crossed zero from below since the point before. The simulator decides that as well. It solves the point first with the trigger clear; if the event occurs, it sets the trigger and solves the point again, so that the solution includes what the statement assigned, and keeps the trigger set for every later evaluation of that point. An event occurs once at a point. The compiled module is the same for all analyses.

The LRM does not say what a crossing is when the expression is exactly zero at a time point, for example at the corner of a piecewise-linear source that lies on a threshold. That is part of the detection and is decided by the simulator. The recommended rule: an event is a change of sign, and zero is not a sign. An expression that touches zero and turns back then has no event, the events of `cross(expr, +1)` and `cross(expr, -1)` alternate, and a comparator that is set by one and reset by the other is in the state of the sign its input last had.

Open question: `absdelta()`. The LRM (5.10.3.4) allows it only in `initial` and `always` blocks of Verilog-AMS, which Verilog-A does not have. OpenVAF accepts it in an analog block and describes it in the table; whether a simulator should schedule it there is not settled.

Random generators
=================
The Verilog specification IEEE-1364 specifies the random generator and the corresponding code for generating the distributions provided by Verilog/Verilog-AMS. This generator uses a 32-bit state and is not very good (just like other 32-bit state random generators). Furthermore, the approach for generating other distributions from the basic uniform random generator is quite inefficient in IEEE-1364. OpenVAF tries to improve this to some extent by mixing the resulting values, avoiding the skipping of certain combinations, and introducing better algorithms for generating other distributions. The improved generators are used by default. If you want the old IEEE-1364 generators, pass the `--ieee1364` command line option. 
