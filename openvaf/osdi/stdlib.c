#ifdef NO_STD
// This was used before. Seems wrong. AB
// typedef int int32_t;
// Maybe this is better... AB
typedef unsigned int uint32_t;
typedef int int32_t;
// End of change AB
typedef long long int64_t;
typedef unsigned long long uint64_t;
#define INT32_MAX 2147483647
#define INT32_MIN (-INT32_MAX - 1)
#define UINT32_MAX 4294967295u
typedef unsigned char bool;
typedef __SIZE_TYPE__ size_t;
extern size_t strlen (const char *__s);
extern void *memcpy (void *__restrict __dest, const void *__restrict __src,
		     size_t __n);
extern void *malloc (size_t __size);
extern void *realloc (void *__ptr, size_t __size);
extern void free (void *__ptr);
typedef struct TmCFile FILE;
extern FILE *fopen (const char *__name, const char *__mode);
extern size_t fread (void *__ptr, size_t __size, size_t __n, FILE *__stream);
extern int ferror (FILE *__stream);
extern int fclose (FILE *__stream);
extern double log(double);
extern double log10(double);
extern double pow(double, double);
extern double sqrt(double);
extern double round(double);
extern double exp(double);
extern double expm1(double);
extern double fabs(double);
extern double floor(double);
extern double lgamma(double);
extern double fmod(double, double);
extern int strcmp(const char*, const char*);
extern int snprintf(char *, size_t, const char *, ...);
#define NULL ((void*)0)
#else
#include <math.h>
#include <stdio.h>
#include "stdlib.h"
#include "string.h"
#endif

#ifndef OSDI_0_5
#include "header/osdi_0_5.h"
#endif

// no header was included explicitly so just use the newest version
#ifndef OSDI_VERSION_MAJOR_CURR
#include "header/osdi_0_5.h"
#endif


char *concat(const char *s1, const char *s2) {
  const size_t len1 = strlen(s1);
  const size_t len2 = strlen(s2);
  char *result = malloc(len1 + len2 + 1);
  if (result == NULL) {
    return NULL;
  }
  memcpy(result, s1, len1);
  memcpy(result + len1, s2, len2 + 1);
  return result;
}

typedef void (*osdi_log_ptr)(void *handle, char *msg, uint32_t lvl);
extern osdi_log_ptr osdi_log;

#define SCMP(p1, p2, s1, s2, eq) for(p1=s1, p2=s2;*p1 && *p2 && *p1==*p2;p1++, p2++); eq = (*p1==*p2);

double simparam(void *params_, void *handle, uint32_t *flags, char *name) {
  OsdiSimParas *params = params_;
  for (int i = 0; params->names[i]; i++) {
    char *p1, *p2;
    int eq;
    SCMP(p1, p2, params->names[i], name, eq);
    // if (strcmp(params->names[i], name) == 0) {
    if (eq) {
      return params->vals[i];
    }
  }
  *flags |= EVAL_RET_FLAG_FATAL;
  char *msg = concat("unknown $simparam", name);
  if (msg == NULL) {
    osdi_log(handle, "unknown $simparam %s", LOG_LVL_FATAL | LOG_FMT_ERR);
  } else {
    osdi_log(handle, msg, LOG_LVL_FATAL);
  }
  return 0.0;
}

double simparam_opt(void *params_, char *name, double default_val) {
  OsdiSimParas *params = params_;
  for (int i = 0; params->names[i]; i++) {
    char *p1, *p2;
    int eq;
    SCMP(p1, p2, params->names[i], name, eq);
    // if (strcmp(params->names[i], name) == 0) {
    if (eq) {
      return params->vals[i];
    }
  }
  return default_val;
}

extern int strcmp(const char *__s1, const char *__s2);

// the table of texts, at the end of this file
char *str_alloc(int len);
const char *str_intern(char *text, int made);

// The value of $simparam$str(name) is the library's own copy of the text that
// the simulator has for the name, in the table of texts: the simulator's text
// need only be valid during the call that is given it, and a module keeps the
// string for longer (in a variable, in an output variable, as the value of a
// parameter). Equal texts are one entry of the table. Without memory the string
// is empty, as that of $swrite. A null pointer in the place of a text is read
// as the empty text.
//
// A call that every evaluation makes is given the same few texts again and
// again, and the table takes a block of memory, a hash and its lock for each.
// So simparam_str keeps what it returned before, in two levels, and asks the
// table only for a text that it did not return yet. What a level gives is a
// text of the table of texts (never freed, never changed) that was compared
// equal with the simulator's text in this call (strcmp): so it does not matter
// which name, instance or thread that text was returned to before. (Where the
// table had no memory for the empty text, the text of a level is the empty
// string of the library; the same holds of it.)
//
// The first places (simstr_last): 64 places, one for a name at each position
// of the simulator's list (the position modulo 64). A place holds the text
// that was entered last for its name; or, while none was entered for it, the
// first text of the name that was found in the index (a call for another name
// had brought that text); or NULL. A text is entered by the call that finds it
// in neither level and takes the way through the table. A name that has one
// text finds it there with one comparison from its second call on, whichever
// name brought the text first. Two names of a list share a place only in a
// list of more than 64 names. A place that holds a text is not changed by a
// call that finds its text in the index: threads whose instances each have a
// text of their own for one name would write that one place in every call,
// and a place that many threads write is slow for each of them. Only an empty
// place takes a text that was found in the index, once (a compare-exchange
// from NULL). So a text that is not the one at the first place of its name is
// found in the index in every call. The text that pays this is one that the
// name had before another was entered for it, and it pays for as long as the
// library is loaded: once an operating point was run behind a transient, the
// analysis type of every later transient.
//
// The index (simstr_index): every text that simparam_str returned, found by a
// hash of the characters of the text. A name with many texts (the name of the
// instance, which a simulator gives to each instance) finds each of them
// there. The index is an array of a power of two of places. A place is a text
// or NULL, and a text is in the first free place from the one that its hash
// selects. A text that was entered is never removed and never moved, and at
// most half of the places are taken, so a search ends at a free place.
//
// The threads that evaluate instances at the same time share both levels, and
// they read them without a lock; a call that finds its text in one of them
// writes nothing, but for the one write that an empty first place takes. A
// place of either level is one pointer, read and written
// atomically; it is written when its text is complete; and a place of the
// index is written once, so a reader sees it free or with its text for good.
// Entering a text takes a lock (simstr_busy). Before the array would be
// more than half full it is replaced by one with twice the places. The array
// that was replaced is not freed, because a thread may still be reading it
// (all replaced arrays together are smaller than the one in use); such a
// thread misses the texts that came later and takes the way through the
// table, which gives it the same text. Without memory for a larger array the
// index stays as it is and a text without room is not entered. A call for such
// a text that does not find it at its first place takes the way through the
// table: it copies the text (a block of memory, the lock of the table) and
// tries to enter it again, and it gives the empty string if it finds no memory
// for the copy, although the table has the text.
//
// All of this is static data of this file, like the table of texts: a library
// has one set of first places and one index in each part (the set-up of the
// model, the set-up of the instance, the evaluation) of each module that has
// the call.
#define SIMSTR_LAST_BITS 6
static const char *simstr_last[1 << SIMSTR_LAST_BITS];

typedef struct SimstrIndex {
  // the number of places less one
  size_t mask;
  const char *place[];
} SimstrIndex;

static SimstrIndex *simstr_index;
// the number of texts in the index, and 1 while a thread enters one
static size_t simstr_count;
static int simstr_busy;

// A sum of the hash with one more number: the sum is rotated, the number is
// written over it with xor, and the result is multiplied with an odd constant.
static inline uint64_t simstr_add(uint64_t sum, uint64_t number) {
  return ((sum << 27 | sum >> 37) ^ number) * 0x9e3779b97f4a7c15ull;
}

// The hash of the len characters of text. It reads the characters of the text
// and no byte behind them (len comes from strlen). Eight characters are one
// number, and the rest of fewer than eight is the last number. The numbers go
// to four sums in turn, so that the processor has four of them in work at a
// time; the sums are added, each rotated by its own count, and the result is
// folded and multiplied. The low bits of a product know only the low bits of
// its factors, and the place is selected by the low bits of the hash: so the
// product is written over itself with its bytes in the opposite order (xor),
// which brings its high bits, where every character has arrived, to the low
// end. (With one fold by a shift in place of that, the texts of a small index
// that differ in their last digit went to few places.) Up to that last step
// each step can be undone for the number that it takes in, so two texts of one
// length that differ in one character differ there; the last step keeps 32
// bits of it. It is not made to withstand texts that are chosen against it:
// they are found right and slowly, in the run of the user who names them so.
// The function is a part of the call that asks (always_inline): a call of its
// own costs as much as the hash of a short text.
static inline __attribute__((always_inline)) uint64_t
simstr_hash(const char *text, size_t len) {
  uint64_t sum[4] = {len, 0, 0, 0};
  uint64_t number;
  for (; len >= 32; text += 32, len -= 32) {
    for (int k = 0; k < 4; k++) {
      memcpy(&number, text + 8 * k, 8);
      sum[k] = simstr_add(sum[k], number);
    }
  }
  for (int k = 0; len >= 8; k++, text += 8, len -= 8) {
    memcpy(&number, text, 8);
    sum[k] = simstr_add(sum[k], number);
  }
  // the rest: its first four and its last four characters, or its first, its
  // middle and its last one (some of them are taken twice)
  if (len >= 4) {
    uint32_t first, last;
    memcpy(&first, text, 4);
    memcpy(&last, text + len - 4, 4);
    number = first | (uint64_t)last << 32;
  } else if (len != 0) {
    number = (unsigned char)text[0] | (uint64_t)(unsigned char)text[len >> 1] << 8 |
             (uint64_t)(unsigned char)text[len - 1] << 16;
  } else {
    number = 0;
  }
  sum[3] = simstr_add(sum[3], number);
  uint64_t hash = sum[0] + (sum[1] << 13 | sum[1] >> 51) +
                  (sum[2] << 29 | sum[2] >> 35) + (sum[3] << 47 | sum[3] >> 17);
  hash ^= hash >> 32;
  hash *= 0xff51afd7ed558ccdull;
  return hash ^ __builtin_bswap64(hash);
}

// The text of the index that is equal to val, whose hash is hash; NULL if the
// index does not have it. No lock.
static const char *simstr_find(uint64_t hash, const char *val) {
  const SimstrIndex *index = __atomic_load_n(&simstr_index, __ATOMIC_ACQUIRE);
  if (index == NULL) {
    return NULL;
  }
  for (size_t at = (size_t)hash & index->mask;; at = (at + 1) & index->mask) {
    const char *text = __atomic_load_n(&index->place[at], __ATOMIC_ACQUIRE);
    if (text == NULL || strcmp(text, val) == 0) {
      return text;
    }
  }
}

// The place of index where a text equal to text is, or the free place where
// text belongs. For the thread that has the lock.
static const char **simstr_place(SimstrIndex *index, const char *text) {
  size_t at = (size_t)simstr_hash(text, strlen(text)) & index->mask;
  while (index->place[at] != NULL && strcmp(index->place[at], text) != 0) {
    at = (at + 1) & index->mask;
  }
  return &index->place[at];
}

// Enters text, a text of the table of texts, into the index. Returns the text
// that the index has for these characters: text, or the equal one that another
// thread entered meanwhile. Without memory for a larger array, text is not
// entered.
static const char *simstr_enter(const char *text) {
  while (__atomic_exchange_n(&simstr_busy, 1, __ATOMIC_ACQUIRE)) {
  }
  // only the thread with the lock writes simstr_index
  SimstrIndex *index = simstr_index;
  const char *has = index == NULL ? NULL : *simstr_place(index, text);
  if (has == NULL) {
    if (index == NULL || 2 * (simstr_count + 1) > index->mask + 1) {
      // twice the places, 64 at first
      size_t places = index == NULL ? 64 : 2 * (index->mask + 1);
      SimstrIndex *grown = NULL;
      if (places <= (size_t)-1 / (2 * sizeof(const char *))) {
        grown = malloc(sizeof(SimstrIndex) + places * sizeof(const char *));
      }
      if (grown != NULL) {
        grown->mask = places - 1;
        for (size_t i = 0; i < places; i++) {
          grown->place[i] = NULL;
        }
        for (size_t i = 0; index != NULL && i <= index->mask; i++) {
          if (index->place[i] != NULL) {
            *simstr_place(grown, index->place[i]) = index->place[i];
          }
        }
        // a thread that reads the index from now on reads this array, which
        // has every text of the one before
        __atomic_store_n(&simstr_index, grown, __ATOMIC_RELEASE);
      }
      index = grown;
    }
    has = text;
    if (index != NULL) {
      __atomic_store_n(simstr_place(index, text), text, __ATOMIC_RELEASE);
      simstr_count++;
    }
  }
  __atomic_store_n(&simstr_busy, 0, __ATOMIC_RELEASE);
  return has;
}

char *simparam_str(void *params_, void *handle, uint32_t *flags, char *name) {
  OsdiSimParas *params = params_;
  // the names of the string parameters end with a null pointer, like those of
  // the real ones, and have their values at the same places in vals_str
  for (int i = 0; params->vals_str && params->names_str[i]; i++) {
    char *p1, *p2;
    int eq;
    SCMP(p1, p2, params->names_str[i], name, eq);
    if (eq) {
      const char *val = params->vals_str[i];
      if (val == NULL) {
        val = "";
      }
      // the first place of the name
      const char **first = &simstr_last[i & ((1 << SIMSTR_LAST_BITS) - 1)];
      const char *last = __atomic_load_n(first, __ATOMIC_ACQUIRE);
      if (last != NULL && strcmp(last, val) == 0) {
        return (char *)last;
      }
      // the index: a text that it has is returned
      size_t len = strlen(val);
      const char *own = simstr_find(simstr_hash(val, len), val);
      if (own != NULL) {
        if (last == NULL) {
          // the name has no first place yet (a call for another name brought
          // the text): the place takes the text if it is still empty, which is
          // one write for a place, ever; a place that holds a text stays as
          // it is
          __atomic_compare_exchange_n(first, &last, own, 0, __ATOMIC_RELEASE,
                                      __ATOMIC_RELAXED);
        }
        return (char *)own;
      }
      // the table of texts
      char *text = len > INT32_MAX ? NULL : str_alloc((int)len);
      if (text != NULL) {
        // the end is written here: the text of the table ends within its block
        // whatever becomes of the simulator's text meanwhile
        memcpy(text, val, len);
        text[len] = '\0';
      }
      own = str_intern(text, 0);
      if (len != 0 && own[0] == '\0') {
        // no memory: the empty string, and nothing to keep
        return (char *)own;
      }
      own = simstr_enter(own);
      // the text that was entered last for the name
      __atomic_store_n(first, own, __ATOMIC_RELEASE);
      return (char *)own;
    }
  }
  *flags |= EVAL_RET_FLAG_FATAL;

  char *msg = concat("unknown $simparam_str", name);
  if (msg == NULL) {
    osdi_log(handle, "unknown $simparam_str %s", LOG_LVL_FATAL | LOG_FMT_ERR);
  } else {
    osdi_log(handle, msg, LOG_LVL_FATAL);
  }

  return "�";
}

// The name that %m prints (Verilog-AMS 2023, 9.4.4): the string simulation
// parameter "instance" of the call in which the task runs, and the name of the
// module where the simulator passes no such string or an empty one, or no
// simulation parameters at all (a set-up without $simparam never read them).
// That is no error, unlike a string that $simparam$str does not find: nothing
// is logged and no flag is set.
char *instance_name(void *params_, char *module) {
  OsdiSimParas *params = params_;
  for (int i = 0; params && params->names_str && params->vals_str &&
                  params->names_str[i];
       i++) {
    char *p1, *p2;
    int eq;
    SCMP(p1, p2, params->names_str[i], "instance", eq);
    if (eq) {
      char *name = params->vals_str[i];
      return name && *name ? name : module;
    }
  }
  return module;
}

void push_error(OsdiInitError **dst, uint32_t *len, uint32_t *cap,
                OsdiInitError err) {
  if (*dst == NULL) {
    *cap = 8;
    *dst = malloc(8 * sizeof(OsdiInitError));
  } else if (*cap <= *len) {
    *cap = 2 * (*len);
    *dst = realloc(*dst, *cap * sizeof(OsdiInitError));
  }

  (*dst)[*len] = err;
  *len += 1;
}

void push_invalid_param_err(void **dst, uint32_t *len, uint32_t *cap,
                            uint32_t param) {
  OsdiInitError err = (OsdiInitError){
      .code = INIT_ERR_OUT_OF_BOUNDS,
      .payload =
          (OsdiInitErrorPayload){
              .parameter_id = param,
          },
  };

  push_error((OsdiInitError **)dst, len, cap, err);
}

// A local parameter (a localparam, or a parameter of a named block) has a value outside
// of its range of values. It is none of the parameters of the descriptor, so that an
// OsdiInitError, which names a parameter by its id there, cannot report it: it is the
// message of a $fatal. A simulator may free a message that comes without LOG_FMT_ERR
// (VACASK does), so it gets a copy of msg.
void local_param_out_of_bounds(void *handle, uint32_t *flags, char *msg) {
  *flags |= EVAL_RET_FLAG_FATAL;
  char *copy = concat(msg, "");
  if (copy == NULL) {
    osdi_log(handle, msg, LOG_LVL_FATAL | LOG_FMT_ERR);
  } else {
    osdi_log(handle, copy, LOG_LVL_FATAL);
  }
}

void bound_step(double *dst, double val) { *dst = val; }

// Random number generation ($random, $arandom)

// MurmurHash3 finalizer
static uint32_t vams_fmix32(uint32_t h) {
  h ^= h >> 16;
  h *= 0x85ebca6bu;
  h ^= h >> 13;
  h *= 0xc2b2ae35u;
  h ^= h >> 16;
  return h;
}

// 0x9e3779b9 = 2^32/golden ratio
uint32_t vams_mix32(uint32_t base, uint32_t site_id) {
  return vams_fmix32(base ^ vams_fmix32(site_id + 0x9e3779b9u));
}

// IEEE 1364-2005 compatible generators
// ====================================

// Core generator
static double uniform(int32_t *seed, double start, double end) {
      double d = 0.00000011920928955078125;
      double a, b, c;
      uint32_t oldseed, newseed;

      oldseed = (uint32_t)*seed;
      if (oldseed == 0)
            oldseed = 259341593u;

      if (start >= end) {
            a = 0.0;
            b = 2147483647.0;
      } else {
            a = (double)start;
            b = (double)end;
      }

      /* Original routine used signed arithmetic, and the (frequent)
       * overflows trigger "Undefined Behavior" according to the
       * C standard (both c89 and c99).  Using unsigned arithmetic
       * forces a conforming C implementation to get the result
       * that the IEEE-1364-2001 committee wants.
       */
      newseed = 69069u * oldseed + 1u;

      *seed = (int32_t)newseed;

#if 0
      /* Cadence-donated conversion from unsigned int to double */
      {
            union { float s; unsigned stemp; } u;
            u.stemp = (newseed >> 9) | 0x3f800000;
            c = (double) u.s;
      }
#else
      /* Equivalent conversion without assuming IEEE 32-bit float */
      /* constant is 2^(-23) */
      c = 1.0 + (newseed >> 9) * 0.00000011920928955078125;
#endif

      c = c + (c*d);
      c = ((b - a) * (c - 1.0)) + a;

      return c;
}

static int32_t rtl_dist_uniform(int32_t *seed, int32_t start, int32_t end) {
      double r;
      int32_t i;

      if (start >= end) return start;

      if (end != INT32_MAX) {
            end++;
            r = uniform(seed, start, end);
            if (r >= 0) {
                  i = (int32_t) r;
            } else {
                  i = (int32_t) (r - 1);
            }
            if (i < start) i = start;
            if (i >= end) i = end - 1;
      } else if (start != INT32_MIN) {
            start--;
            r = uniform(seed, start, end) + 1.0;
            if (r >= 0) {
                  i = (int32_t) r;
            } else {
                  i = (int32_t) (r - 1);
            }
            if (i <= start) i = start + 1;
            if (i > end) i = end;
      } else {
            r = (uniform(seed, start, end) + 2147483648.0) / 4294967295.0;
            r = r * 4294967296.0 - 2147483648.0;

            if (r >= 0) {
                  i = (int32_t) r;
            } else {
                  i = (int32_t) (r - 1);
            }
      }

      return i;
}

static double normal(int32_t* seed, double mean, double deviation) {
    double v1,v2,s;
    s = 1.0;
    while((s >= 1.0) || (s == 0.0)) {
        v1 = uniform(seed,-1,1);
        v2 = uniform(seed,-1,1);
        s = v1 * v1 + v2 * v2;
    }
    s = v1 * sqrt(-2.0 * log(s) / s);
    v1 = (double) deviation;
    v2 = (double) mean;
    return(s * v1 + v2);
}

static double exponential(int32_t *seed, double mean) {
      double n;

      n = uniform(seed, 0, 1);
      if (n != 0.0) {
            n = -log(n) * mean;
      }

      return n;
}

static double poisson(int32_t *seed, double mean) {
      int32_t n;
      double p, q;

      n = 0;
      q = -(double) mean;
      p = exp(q);
      q = uniform(seed, 0, 1);
      while (p < q) {
            n++;
            q = uniform(seed, 0, 1) * q;
      }

      return n;
}

static double chi_square(int32_t *seed, double deg_of_free) {
      double x;
      int32_t k;

      if (fmod(deg_of_free, 2.0) != 0.0) {
            x = normal(seed, 0, 1);
            x = x * x;
      } else {
            x = 0.0;
      }
      for (k = 2; k <= deg_of_free; k = k + 2) {
            x = x + 2 * exponential(seed, 1);
      }

      return x;
}

static double t( int32_t *seed, double deg_of_free) {
      double x, chi2, dv, root;

      chi2 = chi_square(seed, deg_of_free);
      dv = chi2 / (double) deg_of_free;
      root = sqrt(dv);
      x = normal(seed, 0, 1) / root;

      return x;
}

static double erlangian(int32_t *seed, double k, double mean) {
      double x, a, b;
      int32_t i;

      x = 1.0;
      for (i = 1; i <= k; i++) {
            x = x * uniform(seed, 0, 1);
      }
      a = (double) mean;
      b = (double) k;
      x = -a * log(x) / b;

      return x;
}

// $random/$arandom
static int32_t rtl_dist_random(int32_t *seed) {
    return rtl_dist_uniform(seed, INT32_MIN, INT32_MAX);
}

// Normally distributed integer
static int32_t rtl_dist_normal(int32_t* seed, int32_t mean, int32_t sd) {
    double r;
    int32_t i;
    r=normal(seed,mean,sd);
    if(r>=0) {
        i=(int32_t)(r+0.5);
    } else {
        r = -r;
        i=(int32_t)(r+0.5);
        i = -i;
    }
    return (i);
}

// Exponentially distributed integer ($dist_exponential)
static int32_t rtl_dist_exponential(int32_t *seed, int32_t mean) {
      double r;
      int32_t i;

      if (mean > 0) {
            r = exponential(seed, mean);
            if (r >= 0) {
                  i = (int32_t) (r + 0.5);
            } else {
                  r = -r;
                  i = (int32_t) (r + 0.5);
                  i = -i;
            }
      } else {
            // WARNING: Exponential distribution must have a positive mean
            i = 0;
      }

      return i;
}

// Poisson distributed integer ($dist_poisson)
static int32_t rtl_dist_poisson(int32_t *seed, int32_t mean) {
      int32_t i;

      if (mean > 0) {
            i = (int32_t) poisson(seed, mean);
      } else {
            // WARNING: Poisson distribution must have a positive mean
            i = 0;
      }

      return i;
}

// Chi square distributed integer ($dist_chi_square)
static int32_t rtl_dist_chi_square(int32_t *seed, int32_t df) {
      double r;
      int32_t i;

      if (df > 0) {
            r = chi_square(seed, df);
            if (r >= 0) {
                  i = (int32_t) (r + 0.5);
            } else {
                  r = -r;
                  i = (int32_t) (r + 0.5);
                  i = -i;
            }
      } else {
            // WARNING: Chi_square distribution must have positive degree of freedom
            i = 0;
      }

      return i;
}

// t distributed integer ($dist_t)
static int32_t rtl_dist_t(int32_t *seed, int32_t df) {
      double r;
      int32_t i;

      if (df > 0) {
            r = t(seed, df);
            if (r >= 0) {
                  i = (int32_t) (r + 0.5);
            } else {
                  r = -r;
                  i = (int32_t) (r + 0.5);
                  i = -i;
            }
      } else {
            // WARNING: t distribution must have positive degree of freedom
            i = 0;
      }

      return i;
}

// Erlangian distributed integer ($dist_erlang)
static int32_t rtl_dist_erlang(int32_t *seed, int32_t k, int32_t mean) {
      double r;
      int32_t i;

      if (k > 0) {
            r = erlangian(seed, k, mean);
            if (r >= 0) {
                  i = (int32_t) (r + 0.5);
            } else {
                  r = -r;
                  i = (int32_t) (r + 0.5);
                  i = -i;
            }
      } else {
            // WARNING: k-stage erlangian distribution must have positive k
            i = 0;
      }

      return i;
}

// Incompatible, but better generators (used for now)
// ==================================================

// Core generator
static int32_t random_alt(int32_t *seed) {
    uint32_t s = (uint32_t)*seed;
    // if (s == 0) s = 259341593;       // same substitution as uniform() in IEEE 1364-2005, so a shared
                                        // seed variable gives the same state sequence
                                        // no substitution needed because vams_fmix32() mixes bits.
    s = 69069u * s + 1u;
    *seed = (int32_t)s;
    return (int32_t)vams_fmix32(s);     // full 32 bits, all bits well mixed
}

static double uniform_alt(int32_t *seed, double a, double b) {
    double u = ((double)(uint32_t)random_alt(seed) + 0.5) * 0x1p-32;   /* (0,1) */
    return a * (1.0 - u) + b * u;
}

static double normal_alt(int32_t* seed, double mean, double deviation) {
    double v1,v2,s;
    s = 1.0;
    while((s >= 1.0) || (s == 0.0)) {
        v1 = uniform_alt(seed,-1,1);
        v2 = uniform_alt(seed,-1,1);
        s = v1 * v1 + v2 * v2;
    }
    s = v1 * sqrt(-2.0 * log(s) / s);
    v1 = (double) deviation;
    v2 = (double) mean;
    return(s * v1 + v2);
}

static double exponential_alt(int32_t *seed, double mean) {
    double n;

    n = uniform_alt(seed, 0, 1);
    if (n != 0.0) { // can never happen, uniform_alt() never returns 0, 1
          n = -log(n) * mean;
    }

    return n;
}

/* Poisson(mean), mean > 0. Returns an integer-valued double (no saturation here).
 * mean < 10:  inversion by sequential search, exactly 1 draw, O(mean) arithmetic.
 * mean >= 10: PTRS, transformed rejection with squeeze (W. Hörmann, "The transformed
 *             rejection method for generating Poisson random variables", Insurance:
 *             Mathematics and Economics 12, 1993). 2 draws per try, acceptance ~0.9 or
 *             better, O(1) expected for any mean. Same algorithm and constants as numpy.
 * The IEEE multiplicative method needs mean+1 draws on average and breaks for mean > ~745
 * (exp(-mean) underflows to 0, so the result gets stuck near 744).
 * Note: lgamma() writes the global signgam. Use lgamma_r() if eval runs multithreaded. */
static double poisson_alt(int32_t *seed, double mean) {
    if (mean < 10.0) {
        double u = uniform_alt(seed, 0, 1);
        double p = exp(-mean), F = p;
        int32_t k = 0;
        while (u > F && p > 0.0) {      /* p > 0: stop if F stalls below u by rounding */
            k++;
            p *= mean / k;
            F += p;
        }
        return (double)k;
    }
    double slam = sqrt(mean), loglam = log(mean);
    double b = 0.931 + 2.53 * slam;
    double a = -0.059 + 0.02483 * b;
    double invalpha = 1.1239 + 1.1328 / (b - 3.4);
    double vr = 0.9277 - 3.6224 / (b - 2.0);
    for (;;) {
        double U = uniform_alt(seed, 0, 1) - 0.5;   /* never 0: u is never exactly 0.5 */
        double V = uniform_alt(seed, 0, 1);
        double us = 0.5 - fabs(U);                  /* >= 2^-33, no division by 0 */
        double k = floor((2.0 * a / us + b) * U + mean + 0.43);
        if (us >= 0.07 && V <= vr)                  /* squeeze: ~86% of tries */
            return k;
        if (k < 0.0 || (us < 0.013 && V > us))
            continue;
        if (log(V) + log(invalpha) - log(a / (us * us) + b)
                <= -mean + k * loglam - lgamma(k + 1.0))
            return k;
    }
}

/* Gamma(shape, 1), shape >= 1. Marsaglia & Tsang, "A simple method for generating gamma
 * variables", ACM TOMS 26(3), 2000. Per try: 1 normal + 1 uniform, acceptance >= 0.95
 * (-> 1 as shape grows), O(1) for any shape. The squeeze avoids log() in ~98% of tries.
 * (For shape < 1, use gamma_alt(shape+1) * pow(u, 1/shape). That case is not needed here.) */
static double gamma_alt(int32_t *seed, double shape) {
    double d = shape - 1.0 / 3.0, c = 1.0 / sqrt(9.0 * d);
    for (;;) {
        double x, v;
        do {
            x = normal_alt(seed, 0, 1);
            v = 1.0 + c * x;
        } while (v <= 0.0);
        v = v * v * v;
        double u = uniform_alt(seed, 0, 1);
        double x2 = x * x;
        if (u < 1.0 - 0.0331 * x2 * x2)                         /* squeeze */
            return d * v;
        if (log(u) < 0.5 * x2 + d * (1.0 - v + log(v)))
            return d * v;
    }
}

/* Chi-square(df), df > 0. chi2(df) = 2*Gamma(df/2, 1), O(1) for any df.
 * df == 1 uses z^2 directly: it is exact, cheaper, and avoids Gamma shape < 1.
 * The IEEE version sums df/2 exponentials (+ one z^2), which is O(df) draws. */
static double chi_square_alt(int32_t *seed, double deg_of_free) {
    if (deg_of_free == 1.0) {
        double z = normal_alt(seed, 0, 1);
        return z * z;
    }
    return 2.0 * gamma_alt(seed, 0.5 * (double)deg_of_free);
}

/* Student t(df), df > 0. Bailey's polar method (R. W. Bailey, "Polar generation of random
 * variates with the t-distribution", Math. Comp. 62(206), 1994): exact for any df.
 * Per try: 2 uniforms, acceptance pi/4. The IEEE route normal/sqrt(chi2/df) costs O(df) draws.
 * W^(-2/df) - 1 is computed as expm1(-2 log(W)/df) to avoid cancellation for large df.
 * U != 0 (2u-1 has an odd numerator), so W > 0 and log(W) is finite. */
static double t_alt(int32_t *seed, double deg_of_free) {
    double n = (double)deg_of_free, U, V, W;
    do {
        U = uniform_alt(seed, -1, 1);
        V = uniform_alt(seed, -1, 1);
        W = U * U + V * V;
    } while (W >= 1.0);
    return U * sqrt(n * expm1(-2.0 * log(W) / n) / W);
}

/* Erlang(k, mean) = Gamma(k, 1) * mean / k, k > 0. Result has the given mean (as IEEE).
 * k <= 3:  product of k uniforms, 1 log (exact, cheaper than gamma_alt for tiny k;
 *          no underflow since each u >= 2^-33).
 * k > 3:   gamma_alt, O(1). The IEEE version multiplies k uniforms, which is O(k) draws
 *          and underflows to 0 for k > ~1000 (log(0) = -inf, result +inf * mean). */
static double erlang_alt(int32_t *seed, double k, double mean) {
    double g;
    if (k <= 3.0) {
        double x = uniform_alt(seed, 0, 1);
        for (int32_t i = 1; i < k; i++)
            x *= uniform_alt(seed, 0, 1);
        g = -log(x);
    } else {
        g = gamma_alt(seed, (double)k);
    }
    return g * mean / (double)k;
}

// Uniformly distributed integer
static int32_t rtl_dist_uniform_alt(int32_t *seed, int32_t lo, int32_t hi) {
    if (lo >= hi) return lo;
    uint32_t span = (uint32_t)hi - (uint32_t)lo;
    if (span == UINT32_MAX) return random_alt(seed);
    uint32_t n = span + 1u, thresh = (0u - n) % n;
    uint64_t m;
    do m = (uint64_t)(uint32_t)random_alt(seed) * n; while ((uint32_t)m < thresh);
    return (int32_t)((uint32_t)lo + (uint32_t)(m >> 32));
}

// Normally distributed integer
static int32_t rtl_dist_normal_alt(int32_t* seed, int32_t mean, int32_t sd) {
    /* Round in double (half away from zero, as the IEEE code), saturate,
     * then convert. Converting an out-of-range double to int32_t is UB. */
    double d = round(normal_alt(seed, (double)mean, (double)sd));
    if (d >= 2147483647.0)  return INT32_MAX;
    if (d <= -2147483648.0) return INT32_MIN;
    return (int32_t)d;
}

// Exponentially distributed integer ($dist_exponential)
int32_t rtl_dist_exponential_alt(int32_t *seed, int32_t mean) {
    /* mean > 0 => r in (0, 22.87*mean]; r < 0 is impossible because u is in (0,1).
     * Round half away from zero (same as the IEEE (r+0.5) for r >= 0), saturate,
     * then convert. Overflow is possible for mean > ~9.39e7. */
    if (mean <= 0) return 0;
    double d = round(exponential_alt(seed, (double)mean));
    if (d >= 2147483647.0) return INT32_MAX;
    return (int32_t)d;
}

// Poisson distributed integer ($dist_poisson)
int32_t rtl_dist_poisson_alt(int32_t *seed, int32_t mean) {
    /* As IEEE: mean <= 0 returns 0 and does not advance the seed. */
    if (mean <= 0) return 0;
    double d = poisson_alt(seed, (double)mean);    /* integer-valued, >= 0 */
    if (d >= 2147483647.0) return INT32_MAX;
    return (int32_t)d;
}

// Chi square distributed integer ($dist_chi_square)
int32_t rtl_dist_chi_square_alt(int32_t *seed, int32_t df) {
    /* As IEEE: df <= 0 returns 0 and does not advance the seed.
     * Round half away from zero, saturate (overflow possible for df near INT32_MAX). */
    if (df <= 0) return 0;
    double d = round(chi_square_alt(seed, df));
    if (d >= 2147483647.0) return INT32_MAX;
    return (int32_t)d;
}

// t distributed integer ($dist_t)
int32_t rtl_dist_t_alt(int32_t *seed, int32_t df) {
    /* As IEEE: df <= 0 returns 0 and does not advance the seed.
     * Round half away from zero, saturate both ways (heavy tails: df = 1 is Cauchy). */
    if (df <= 0) return 0;
    double d = round(t_alt(seed, df));
    if (d >= 2147483647.0)  return INT32_MAX;
    if (d <= -2147483648.0) return INT32_MIN;
    return (int32_t)d;
}

// Erlangian distributed integer ($dist_erlang)
int32_t rtl_dist_erlang_alt(int32_t *seed, int32_t k, int32_t mean) {
    /* As IEEE: k <= 0 returns 0 and does not advance the seed. mean is not checked
     * (mean < 0 gives values <= 0, mean == 0 gives 0, as IEEE).
     * Round half away from zero, saturate both ways. */
    if (k <= 0) return 0;
    double d = round(erlang_alt(seed, k, (double)mean));
    if (d >= 2147483647.0)  return INT32_MAX;
    if (d <= -2147483648.0) return INT32_MIN;
    return (int32_t)d;
}

// MIR has no pointers. A generator gen(int32_t *seed, ...) is split into two
// pure functions of the old seed, called by the compiled code:
//   prefix_next(seed, ...)   the new seed
//   prefix_value(seed, ...)  the generated value
// params are the declarations of the arguments after the seed, args their
// names. Both lists start with a comma, () if there are none, e.g.
//   VAMS_RANDOM_PAIR(vams_uniform_int, int32_t, rtl_dist_uniform_alt,
//                    (, int32_t lo, int32_t hi), (, lo, hi))
#define VAMS_UNPAREN(...) __VA_ARGS__
#define VAMS_RANDOM_PAIR(prefix, ret_t, gen, params, args)                     \
  int32_t prefix##_next(int32_t seed VAMS_UNPAREN params) {                    \
    gen(&seed VAMS_UNPAREN args);                                              \
    return seed;                                                               \
  }                                                                            \
  ret_t prefix##_value(int32_t seed VAMS_UNPAREN params) {                     \
    return gen(&seed VAMS_UNPAREN args);                                       \
  }

// Alternative generator wrappers
// $random/$arandom
VAMS_RANDOM_PAIR(vams_random, int32_t, random_alt, (), ())
// Uniformly distributed integer on [lo, hi]
VAMS_RANDOM_PAIR(vams_uniform_int, int32_t, rtl_dist_uniform_alt,
                 (, int32_t lo, int32_t hi), (, lo, hi))
// Normally distributed integer
VAMS_RANDOM_PAIR(vams_normal_int, int32_t, rtl_dist_normal_alt,
                 (, int32_t mean, int32_t sd), (, mean, sd))
// Exponentially distributed integer
VAMS_RANDOM_PAIR(vams_exponential_int, int32_t, rtl_dist_exponential_alt,
                 (, int32_t mean), (, mean))
// Poisson distributed integer
VAMS_RANDOM_PAIR(vams_poisson_int, int32_t, rtl_dist_poisson_alt,
                 (, int32_t mean), (, mean))
// Chi square distributed integer
VAMS_RANDOM_PAIR(vams_chi_square_int, int32_t, rtl_dist_chi_square_alt,
                 (, int32_t df), (, df))
// t distributed integer
VAMS_RANDOM_PAIR(vams_t_int, int32_t, rtl_dist_t_alt, (, int32_t df), (, df))
// Erlangian distributed integer
VAMS_RANDOM_PAIR(vams_erlang_int, int32_t, rtl_dist_erlang_alt,
                 (, int32_t k, int32_t mean), (, k, mean))
// Uniformly distributed real on (a, b)
VAMS_RANDOM_PAIR(vams_uniform_real, double, uniform_alt,
                 (, double a, double b), (, a, b))
// Normally distributed real
VAMS_RANDOM_PAIR(vams_normal_real, double, normal_alt,
                 (, double mean, double sd), (, mean, sd))
// Exponentially distributed real
VAMS_RANDOM_PAIR(vams_exponential_real, double, exponential_alt,
                 (, double mean), (, mean))
// Poisson distributed real (integer-valued)
VAMS_RANDOM_PAIR(vams_poisson_real, double, poisson_alt,
                 (, double mean), (, mean))
// Chi square distributed real
VAMS_RANDOM_PAIR(vams_chi_square_real, double, chi_square_alt,
                 (, double df), (, df))
// t distributed real
VAMS_RANDOM_PAIR(vams_t_real, double, t_alt, (, double df), (, df))
// Erlangian distributed real
VAMS_RANDOM_PAIR(vams_erlang_real, double, erlang_alt,
                 (, double k, double mean), (, k, mean))

// IEEE 1364-2005 generator wrappers
// $random/$arandom
VAMS_RANDOM_PAIR(vams_random_ieee, int32_t, rtl_dist_random, (), ())
// Uniformly distributed integer on [start, end]
VAMS_RANDOM_PAIR(vams_uniform_int_ieee, int32_t, rtl_dist_uniform,
                 (, int32_t start, int32_t end), (, start, end))
// Normally distributed integer
VAMS_RANDOM_PAIR(vams_normal_int_ieee, int32_t, rtl_dist_normal,
                 (, int32_t mean, int32_t sd), (, mean, sd))
// Exponentially distributed integer
VAMS_RANDOM_PAIR(vams_exponential_int_ieee, int32_t, rtl_dist_exponential,
                 (, int32_t mean), (, mean))
// Poisson distributed integer
VAMS_RANDOM_PAIR(vams_poisson_int_ieee, int32_t, rtl_dist_poisson,
                 (, int32_t mean), (, mean))
// Chi square distributed integer
VAMS_RANDOM_PAIR(vams_chi_square_int_ieee, int32_t, rtl_dist_chi_square,
                 (, int32_t df), (, df))
// t distributed integer
VAMS_RANDOM_PAIR(vams_t_int_ieee, int32_t, rtl_dist_t, (, int32_t df), (, df))
// Erlangian distributed integer
VAMS_RANDOM_PAIR(vams_erlang_int_ieee, int32_t, rtl_dist_erlang,
                 (, int32_t k, int32_t mean), (, k, mean))
// Uniformly distributed real on [start, end] (start >= end: [0, 2^31-1])
VAMS_RANDOM_PAIR(vams_uniform_real_ieee, double, uniform,
                 (, double start, double end), (, start, end))
// Normally distributed real
VAMS_RANDOM_PAIR(vams_normal_real_ieee, double, normal,
                 (, double mean, double sd), (, mean, sd))
// Exponentially distributed real
VAMS_RANDOM_PAIR(vams_exponential_real_ieee, double, exponential,
                 (, double mean), (, mean))
// Poisson distributed real (integer-valued)
VAMS_RANDOM_PAIR(vams_poisson_real_ieee, double, poisson,
                 (, double mean), (, mean))
// Chi square distributed real
VAMS_RANDOM_PAIR(vams_chi_square_real_ieee, double, chi_square,
                 (, double df), (, df))
// t distributed real
VAMS_RANDOM_PAIR(vams_t_real_ieee, double, t, (, double df), (, df))
// Erlangian distributed real
VAMS_RANDOM_PAIR(vams_erlang_real_ieee, double, erlangian,
                 (, double k, double mean), (, k, mean))

// Initial state of the random number generator with site id site_id that is
// seeded by the simulator. Reads entity_seed only if INIT_HIDDEN_STATE is set
// (older simulators pass a shorter OsdiInitInfo).
int32_t vams_site_seed(OsdiInitInfo *info, uint32_t site_id) {
  if (!(info->flags & INIT_HIDDEN_STATE))
    return 0;
  return (int32_t)vams_mix32(info->entity_seed, site_id);
}

#define FMT_OFF 6
#define NUM_FMT 11
const char FMT_CHARS[NUM_FMT] = {'a', 'f', 'p', 'n', 'u', 'm',
                                 ' ', 'k', 'M', 'G', 'T'};
const double EXP[NUM_FMT] = {1e18, 1e15, 1e12, 1e9,  1e6,  1e3,
                             1,    1e-3, 1e-6, 1e-9, 1e-12};
// Index into FMT_CHARS and EXP of the scale factor %r prints val with: the
// largest one that leaves a magnitude of at least 1 (below 1000 unless val is
// beyond T or a). Zero, inf and NaN are printed without a scale factor.
int fmt_char_idx(double val) {
  double mag = fabs(val);
  // !(mag > 0) is true for 0 and NaN, mag * 0 is NaN for inf
  if (!(mag > 0.0) || mag * 0.0 != 0.0) {
    return FMT_OFF;
  }
  for (int i = NUM_FMT - 1; i > 0; i--) {
    if (mag * EXP[i] >= 1.0) {
      return i;
    }
  }
  return 0;
}

// The text of val for %b: its binary digits without leading zeros ("0" for 0,
// 32 digits for a negative value). The caller frees it.
// The binary digits of val for %b: no zeros in front (0 is "0") but those that make
// min_digits digits of it, as %08b asks for.
char *fmt_binary(int val, int min_digits) {
  // __builtin_clz(0) is undefined
  int len = val == 0 ? 1 : 32 - __builtin_clz(val);
  if (len < min_digits) {
    len = min_digits;
  }
  char *res = malloc(len + 1);
  if (res == NULL) {
    return NULL;
  }
  res[len] = '\0';
  for (int i = 1; i < len + 1; i++) {
    if (val & 1) {
      res[len - i] = '1';
    } else {
      res[len - i] = '0';
    }
    val >>= 1;
  }

  return res;
}

// $discontinuity(degree): -1 inside a $limit function sets the limiting flag,
// other negative degrees are ignored, a nonnegative degree updates the slot
// (smallest nonnegative degree, -1 if none). slot is NULL if the module has none.
void discontinuity(int *flags, int *slot, int in_limit, int degree) {
  if (degree < 0) {
    if (degree == -1 && in_limit) {
      *flags |= EVAL_RET_FLAG_LIM;
    }
  } else if (slot && (*slot < 0 || degree < *slot)) {
    *slot = degree;
  }
}

// A module with monitored events was evaluated without SCHEDULES_EVENTS: its
// simulator never sets a trigger. Reports it once per module. reported is the
// flag of the module, shared by all its instances. Threads may evaluate
// instances at the same time, the atomic exchange lets exactly one of them
// report. A simulator may free a message that comes without LOG_FMT_ERR
// (VACASK does), so it gets a copy of msg.
void events_not_scheduled(void *handle, int *reported, char *msg) {
  if (__atomic_load_n(reported, __ATOMIC_RELAXED) ||
      __atomic_exchange_n(reported, 1, __ATOMIC_RELAXED)) {
    return;
  }
  char *copy = concat(msg, "");
  if (copy == NULL) {
    osdi_log(handle, msg, LOG_LVL_WARN | LOG_FMT_ERR);
  } else {
    osdi_log(handle, copy, LOG_LVL_WARN);
  }
}

// Called by every eval() of a module that keeps the offset of an idt() with a
// reset, to find a simulator that does not call accept() (the offset is never
// kept there). latest, the latest time of an evaluation so far, and steps
// are slots of the instance, and accept() clears steps. A simulator that
// calls accept() for every accepted time point gets to a time later than
// latest at most once between two calls: a rejected point is tried again at
// an earlier time. The second such time without an accept() in between is
// reported, once per module, as events_not_scheduled does.
void accept_not_called(void *handle, int *reported, char *msg, double abstime,
                       double *latest, int *steps) {
  if (!(abstime > *latest)) {
    return;
  }
  *latest = abstime;
  if (*steps == 0) {
    *steps = 1;
    return;
  }
  if (__atomic_load_n(reported, __ATOMIC_RELAXED) ||
      __atomic_exchange_n(reported, 1, __ATOMIC_RELAXED)) {
    return;
  }
  char *copy = concat(msg, "");
  if (copy == NULL) {
    osdi_log(handle, msg, LOG_LVL_WARN | LOG_FMT_ERR);
  } else {
    osdi_log(handle, copy, LOG_LVL_WARN);
  }
}

void set_ret_flag_fatal(int *flags) { *flags |= EVAL_RET_FLAG_FATAL; }

void set_ret_flag_finish(int *flags) { *flags |= EVAL_RET_FLAG_FINISH; }

void set_ret_flag_stop(int *flags) { *flags |= EVAL_RET_FLAG_STOP; }

double store_lim(void *sim_info_, int idx, double val) {
  OsdiSimInfo *sim_info = (OsdiSimInfo *)sim_info_;
  sim_info->next_state[idx] = val;
  return val;
}

int analysis(void *sim_info_, char *name) {
  OsdiSimInfo *sim_info = (OsdiSimInfo *)sim_info_;
  uint32_t flags = sim_info->flags;
  // AB: fixed bug, missing ! in front of strcmp()
  return ((flags & ANALYSIS_AC) && !strcmp(name, "ac")) ||
         ((flags & ANALYSIS_DC) && !strcmp(name, "dc")) ||
         ((flags & ANALYSIS_NOISE) && !strcmp(name, "noise")) ||
         ((flags & ANALYSIS_TRAN) && !strcmp(name, "tran")) ||
         ((flags & ANALYSIS_IC) && !strcmp(name, "ic")) ||
         ((flags & ANALYSIS_STATIC) && !strcmp(name, "static")) ||
         ((flags & ANALYSIS_NODESET) && !strcmp(name, "nodeset"));
}

double store_delay(void *sim_info_, double *dst, double val) {
  OsdiSimInfo *sim_info = (OsdiSimInfo *)sim_info_;
  if (sim_info->flags & ANALYSIS_IC) {
    *dst = val;
    return val;
  }

  return *dst;
}

// $table_model (Verilog-AMS 2023, 9.21), first with the samples in arrays
//
// "Using the above example let us assume the user requests a value for the
// lookup pair (x1,y1). We first look through the set of isolines in y and find
// the pair that bracket y1. Now for each isoline in y we find the two points
// that bracket x1 and interpolate each isoline to find f(x1,yh) and f(x1,yl).
// Having thus generated an isoline in y for the point x1 in x, we may
// interpolate this isoline to find the value f(x1,y1). If the lookup point
// falls off the end of any given isoline then we extrapolate its value on that
// isoline."
//
// A table is a block of doubles, a part of the instance:
//
//   [TM_STATE]   0 while the samples are not captured, 1 from then on; 2 and
//                more if they are no table: the place in TM_BAD of what is
//                wrong, from 2 on
//   [TM_COUNT]   the number of samples without those that are there twice
//   [TM_HEAD..]  what the last look-up has: P coefficients, then the N inputs
//   then         the samples: n rows of the N inputs, from the outermost one,
//                and the value
//   then         2 n doubles if the innermost input has a cubic spline: the
//                second derivatives of the spline of each isoline at its
//                samples, and what their computation needs besides; n doubles
//                if it has a quadratic spline: the slopes at the samples
//   then         what the look-up needs besides, see tm_layout()
//
// What a look-up has is not the value alone. Around the inputs the interpolant
// is a polynomial of each input: of the degree 0 for the closest point, 1 for
// linear interpolation, 2 for a quadratic spline and 3 for a cubic one, and of
// a lower one beyond the samples. The look-up has its Taylor coefficients at
// the inputs, P = the product of (degree + 1) over the inputs, the innermost
// input counting fastest. The module evaluates that polynomial at the inputs,
// where it is the first coefficient, and so has the derivatives of the
// function, of every order, by the rules that it has for a polynomial.
//
// "The state of the data source is captured on the first call to the table
// model function. Any change after this point is ignored." table_store()
// writes the values of the arrays while the samples are not captured, and
// table_locate() captures them: it sorts them, "if the user provides the data
// in random order the system will sort the data into isolines in each
// dimension", and drops a sample that is there twice, "If there are two or
// more data points with the same independent and dependent values, then the
// duplicates shall be ignored".

#define TM_STATE 0
#define TM_COUNT 1
#define TM_HEAD 2
#define TM_MAX_DIM 16

// how an input is interpolated: the degree of the polynomial
#define TM_CLOSEST 0
#define TM_LINEAR 1
#define TM_QUADRATIC 2
#define TM_CUBIC 3
// what holds beyond an end
#define TM_CONSTANT 0
#define TM_BEYOND_LINEAR 1
#define TM_ERROR 2

#define TM_INTERP(c) ((c) & 15u)
#define TM_LOW(c) (((c) >> 4) & 15u)
#define TM_HIGH(c) (((c) >> 8) & 15u)
// The samples are the pairs of noise_table(), see there: a frequency and a
// power; with TM_NOISE_LOG those of noise_table_log()
#define TM_NOISE (1u << 12)
#define TM_NOISE_LOG (1u << 13)

typedef struct {
  uint32_t ndim;
  uint32_t width; // of a row: ndim + 1
  uint32_t cap;   // the number of samples of the arrays
  const uint32_t *ctrl;
  double *rows;
  double *aux;
  double *ws;
  // stride[k]: the number of coefficients of the inputs from k on
  uint32_t stride[TM_MAX_DIM + 1];
  // wsize[k]: what a look-up needs for the input k
  uint32_t wsize[TM_MAX_DIM];
  // lines[k]: the most isolines that a spline of the input k goes through
  uint32_t lines[TM_MAX_DIM];
  // the input of an error, its value there and the samples it is held against
  uint32_t err_dim;
  double err_x, err_lo, err_hi;
} TmTable;

#define TM_ROW(t, i) ((t)->rows + (size_t)(i) * (t)->width)

// The numbers that a spline has for each of its samples besides the sample:
// the second derivative and one for its computation (cubic), or the slope
// (quadratic). None for what is no spline.
static uint32_t tm_spline_numbers(uint32_t interp) {
  return interp == TM_CUBIC ? 2 : interp == TM_QUADRATIC ? 1 : 0;
}

// A table of `n` samples of `ndim` inputs, without its places
static void tm_shape(TmTable *t, uint32_t n, uint32_t ndim,
                     const uint32_t *ctrl) {
  t->ndim = ndim;
  t->width = ndim + 1;
  t->cap = n;
  t->ctrl = ctrl;
  t->rows = NULL;
  t->aux = NULL;
  t->ws = NULL;
  t->stride[ndim] = 1;
  for (uint32_t k = ndim; k-- > 0;) {
    t->stride[k] = t->stride[k + 1] * (TM_INTERP(ctrl[k]) + 1);
    t->lines[k] = n;
    t->wsize[k] = 0;
  }
}

// The parts of the block `tab` for `n` samples. Returns the size of the block,
// which the compiler computes the same way (TableLayout in hir_ty).
static uint32_t tm_layout(TmTable *t, double *tab, uint32_t n, uint32_t ndim,
                          const uint32_t *ctrl) {
  tm_shape(t, n, ndim, ctrl);
  uint32_t off = TM_HEAD + t->stride[0] + ndim;
  t->rows = tab + off;
  off += n * t->width;
  t->aux = tab + off;
  off += tm_spline_numbers(TM_INTERP(ctrl[ndim - 1])) * n;
  t->ws = tab + off;
  for (uint32_t k = 0; k < ndim; k++) {
    const uint32_t spline = tm_spline_numbers(TM_INTERP(ctrl[k]));
    uint32_t w;
    if (spline == 0) {
      // the two isolines around the input
      w = 2 * t->stride[k + 1];
    } else if (k + 1 == ndim) {
      // the spline of an isoline of samples is computed when they are captured
      w = 0;
    } else {
      // every isoline, their values of the input, and the spline through them
      w = n * (t->stride[k + 1] + 1 + spline);
    }
    t->wsize[k] = w;
    off += w;
  }
  return off;
}

// a < b in the order of the inputs from the outermost one, then of the value
static int tm_less(const double *a, const double *b, uint32_t width) {
  for (uint32_t c = 0; c < width; c++) {
    if (a[c] < b[c]) {
      return 1;
    }
    if (a[c] > b[c]) {
      return 0;
    }
  }
  return 0;
}

static void tm_swap(double *a, double *b, uint32_t width) {
  for (uint32_t c = 0; c < width; c++) {
    double tmp = a[c];
    a[c] = b[c];
    b[c] = tmp;
  }
}

static void tm_sift(double *rows, uint32_t root, uint32_t n, uint32_t width) {
  for (;;) {
    uint32_t child = 2 * root + 1;
    if (child >= n) {
      return;
    }
    if (child + 1 < n && tm_less(rows + (size_t)child * width,
                                 rows + (size_t)(child + 1) * width, width)) {
      child++;
    }
    if (!tm_less(rows + (size_t)root * width, rows + (size_t)child * width,
                 width)) {
      return;
    }
    tm_swap(rows + (size_t)root * width, rows + (size_t)child * width, width);
    root = child;
  }
}

// Heap sort: it needs nothing besides the rows
static void tm_sort(double *rows, uint32_t n, uint32_t width) {
  for (uint32_t start = n / 2; start-- > 0;) {
    tm_sift(rows, start, n, width);
  }
  for (uint32_t end = n; end-- > 1;) {
    tm_swap(rows, rows + (size_t)end * width, width);
    tm_sift(rows, 0, end, width);
  }
}

// The first of the samples lo..hi, which are in the order of the input k, that
// has more than `val` for it
static uint32_t tm_upper(const TmTable *t, uint32_t k, uint32_t lo, uint32_t hi,
                         double val) {
  while (lo < hi) {
    uint32_t mid = lo + (hi - lo) / 2;
    if (TM_ROW(t, mid)[k] > val) {
      hi = mid;
    } else {
      lo = mid + 1;
    }
  }
  return lo;
}

// The first of the samples lo..hi that has `val` or more for the input k
static uint32_t tm_lower(const TmTable *t, uint32_t k, uint32_t lo, uint32_t hi,
                         double val) {
  while (lo < hi) {
    uint32_t mid = lo + (hi - lo) / 2;
    if (TM_ROW(t, mid)[k] < val) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo;
}

#define TM_T(j) (t[(size_t)(j) * ts])
#define TM_V(j) (v[(size_t)(j) * vs])

// The second derivatives `M` of the cubic spline through the m samples (t, v)
// at the samples; `c` is for the computation. "If the user selects linear
// extrapolation this leads to a natural spline. If constant extrapolation is
// specified the end point derivative is set to zero thus avoiding a
// discontinuity in the first order derivative at that end point." An end with
// E is a natural one.
static void tm_spline(const double *t, size_t ts, const double *v, size_t vs,
                      uint32_t m, uint32_t low, uint32_t high, double *M,
                      double *c) {
  if (low == TM_CONSTANT) {
    double h = TM_T(1) - TM_T(0);
    c[0] = 0.5;
    M[0] = 3.0 * (TM_V(1) - TM_V(0)) / (h * h);
  } else {
    c[0] = 0.0;
    M[0] = 0.0;
  }
  for (uint32_t i = 1; i + 1 < m; i++) {
    double hl = TM_T(i) - TM_T(i - 1);
    double hr = TM_T(i + 1) - TM_T(i);
    double d = (TM_V(i + 1) - TM_V(i)) / hr - (TM_V(i) - TM_V(i - 1)) / hl;
    double den = (hl + hr) / 3.0 - hl / 6.0 * c[i - 1];
    c[i] = hr / 6.0 / den;
    M[i] = (d - hl / 6.0 * M[i - 1]) / den;
  }
  if (high == TM_CONSTANT) {
    double h = TM_T(m - 1) - TM_T(m - 2);
    double d = -(TM_V(m - 1) - TM_V(m - 2)) / h;
    double den = h / 3.0 - h / 6.0 * c[m - 2];
    M[m - 1] = (d - h / 6.0 * M[m - 2]) / den;
  } else {
    M[m - 1] = 0.0;
  }
  for (uint32_t i = m - 1; i-- > 0;) {
    M[i] -= c[i] * M[i + 1];
  }
}

// The Taylor coefficients at x of the cubic spline with the second derivatives
// M: out[0], out[os], out[2 os] and out[3 os]. Beyond the samples the spline
// goes on as a straight line: "Linear extrapolation extends linearly to the
// requested point from the endpoint using a slope consistent with the selected
// interpolation method."
static void tm_cubic_at(const double *t, size_t ts, const double *v, size_t vs,
                        uint32_t m, const double *M, double x, double *out,
                        size_t os) {
  if (x < TM_T(0)) {
    double h = TM_T(1) - TM_T(0);
    double slope = (TM_V(1) - TM_V(0)) / h - h * (2.0 * M[0] + M[1]) / 6.0;
    out[0] = TM_V(0) + slope * (x - TM_T(0));
    out[os] = slope;
    out[2 * os] = 0.0;
    out[3 * os] = 0.0;
    return;
  }
  if (x > TM_T(m - 1)) {
    double h = TM_T(m - 1) - TM_T(m - 2);
    double slope =
        (TM_V(m - 1) - TM_V(m - 2)) / h + h * (M[m - 2] + 2.0 * M[m - 1]) / 6.0;
    out[0] = TM_V(m - 1) + slope * (x - TM_T(m - 1));
    out[os] = slope;
    out[2 * os] = 0.0;
    out[3 * os] = 0.0;
    return;
  }
  // the last sample at or below x that has one above it
  uint32_t lo = 0, hi = m - 1;
  while (hi - lo > 1) {
    uint32_t mid = lo + (hi - lo) / 2;
    if (TM_T(mid) <= x) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  double h = TM_T(lo + 1) - TM_T(lo);
  double a = (TM_T(lo + 1) - x) / h;
  double b = (x - TM_T(lo)) / h;
  double ml = M[lo], mh = M[lo + 1];
  out[0] = a * TM_V(lo) + b * TM_V(lo + 1) +
           ((a * a * a - a) * ml + (b * b * b - b) * mh) * (h * h / 6.0);
  out[os] = (TM_V(lo + 1) - TM_V(lo)) / h - (3.0 * a * a - 1.0) * h * ml / 6.0 +
            (3.0 * b * b - 1.0) * h * mh / 6.0;
  out[2 * os] = (a * ml + b * mh) / 2.0;
  out[3 * os] = (mh - ml) / h / 6.0;
}

// The slopes `z` of the quadratic spline through the m samples (t, v) at the
// samples. "Quadratic splines are similar to cubic splines, offering more
// efficient evaluation with generally less favorable interpolation results.
// Again one should attempt to avoid end point discontinuities, though it is
// not always possible in this case."
//
// The spline is a parabola between two samples, and two parabolas have the
// same slope where they meet: the mean of the slopes at the ends of a piece is
// the slope of its chord, z[i + 1] = 2 d[i] - z[i]. One slope is free: a
// change of z[0] by e changes z[i] by (-1)^i e.
// - An end with C has no slope, as for the cubic spline: "If constant
//   extrapolation is specified the end point derivative is set to zero thus
//   avoiding a discontinuity in the first order derivative at that end point."
// - Of two ends with C both cannot have none: z[0]^2 + z[m - 1]^2 is the least
//   that it can be.
// - Without an end with C the spline is the one that bends least: the
//   integral of the square of its second derivative, the sum of
//   (z[i + 1] - z[i])^2 / h[i], is the least that it can be, as it is for the
//   natural cubic spline among all functions.
static void tm_quadratic(const double *t, size_t ts, const double *v, size_t vs,
                         uint32_t m, uint32_t low, uint32_t high, double *z) {
  // the slopes for z[0] = 0
  z[0] = 0.0;
  for (uint32_t i = 0; i + 1 < m; i++) {
    z[i + 1] = 2.0 * (TM_V(i + 1) - TM_V(i)) / (TM_T(i + 1) - TM_T(i)) - z[i];
  }
  // (-1)^(m - 1)
  const double last = (m - 1) % 2 == 0 ? 1.0 : -1.0;
  double z0;
  if (low == TM_CONSTANT && high == TM_CONSTANT) {
    z0 = -last * z[m - 1] / 2.0;
  } else if (low == TM_CONSTANT) {
    z0 = 0.0;
  } else if (high == TM_CONSTANT) {
    z0 = -last * z[m - 1];
  } else {
    // The sum of (z[i + 1] - z[i] - 2 (-1)^i z0)^2 / h[i] is least where its
    // derivative by z0 is zero
    double num = 0.0, den = 0.0, sign = 1.0;
    for (uint32_t i = 0; i + 1 < m; i++) {
      double h = TM_T(i + 1) - TM_T(i);
      num += sign * (z[i + 1] - z[i]) / h;
      den += 1.0 / h;
      sign = -sign;
    }
    z0 = num / (2.0 * den);
  }
  double sign = 1.0;
  for (uint32_t i = 0; i < m; i++) {
    z[i] += sign * z0;
    sign = -sign;
  }
}

// The Taylor coefficients at x of the quadratic spline with the slopes z:
// out[0], out[os] and out[2 os]. Beyond the samples the spline goes on as a
// straight line with the slope that it has at the end.
static void tm_quadratic_at(const double *t, size_t ts, const double *v,
                            size_t vs, uint32_t m, const double *z, double x,
                            double *out, size_t os) {
  if (x < TM_T(0)) {
    out[0] = TM_V(0) + z[0] * (x - TM_T(0));
    out[os] = z[0];
    out[2 * os] = 0.0;
    return;
  }
  if (x > TM_T(m - 1)) {
    out[0] = TM_V(m - 1) + z[m - 1] * (x - TM_T(m - 1));
    out[os] = z[m - 1];
    out[2 * os] = 0.0;
    return;
  }
  // the last sample at or below x that has one above it
  uint32_t lo = 0, hi = m - 1;
  while (hi - lo > 1) {
    uint32_t mid = lo + (hi - lo) / 2;
    if (TM_T(mid) <= x) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  double h = TM_T(lo + 1) - TM_T(lo);
  double a = (TM_T(lo + 1) - x) / h;
  double b = (x - TM_T(lo)) / h;
  // half the second derivative of the piece
  double c2 = (z[lo + 1] - z[lo]) / (2.0 * h);
  // the chord and what the parabola has besides: the samples are given back
  out[0] = a * TM_V(lo) + b * TM_V(lo + 1) - c2 * h * h * a * b;
  out[os] = z[lo] + 2.0 * c2 * (x - TM_T(lo));
  out[2 * os] = c2;
}

#undef TM_T
#undef TM_V

// The samples lo..hi have the same values of the inputs before k. "The minimum
// data requirement is to have the product of at least two points per
// dimension", and "the result of the bracketing to produce intermediate points
// (as per Figure 9-2 and description above) must also produce at least two
// points per subsequent lower dimension." Returns 1 where that does not hold;
// computes the spline of each isoline of samples.
static int tm_prepare(TmTable *t, uint32_t k, uint32_t lo, uint32_t hi) {
  uint32_t lines = 0;
  for (uint32_t p = lo, q; p < hi; p = q) {
    q = tm_upper(t, k, p, hi, TM_ROW(t, p)[k]);
    lines++;
    if (k + 1 < t->ndim && tm_prepare(t, k + 1, p, q)) {
      return 1;
    }
  }
  if (lines < 2) {
    t->err_dim = k;
    return 1;
  }
  if (lines > t->lines[k]) {
    t->lines[k] = lines;
  }
  if (k + 1 == t->ndim && TM_INTERP(t->ctrl[k]) == TM_CUBIC) {
    tm_spline(TM_ROW(t, lo) + k, t->width, TM_ROW(t, lo) + t->ndim, t->width,
              hi - lo, TM_LOW(t->ctrl[k]), TM_HIGH(t->ctrl[k]), t->aux + lo,
              t->aux + t->cap + lo);
  }
  if (k + 1 == t->ndim && TM_INTERP(t->ctrl[k]) == TM_QUADRATIC) {
    tm_quadratic(TM_ROW(t, lo) + k, t->width, TM_ROW(t, lo) + t->ndim, t->width,
                 hi - lo, TM_LOW(t->ctrl[k]), TM_HIGH(t->ctrl[k]), t->aux + lo);
  }
  return 0;
}

// what is wrong with samples that are no table
#define TM_FEW 0
#define TM_TWICE 1
#define TM_NOT_FINITE 2
static const char *const TM_BAD[] = {
    "there are less than two samples along an input",
    "two samples have the same inputs and different values",
    "a sample is not a finite number",
};

// What is wrong with the samples of a table in the state `state`, which is
// not that of captured samples
static const char *tm_bad(double state) {
  for (uint32_t k = 0; k < sizeof(TM_BAD) / sizeof(TM_BAD[0]); k++) {
    if (state == 2.0 + k) {
      return TM_BAD[k];
    }
  }
  // a state that nothing here leaves: the block is not that of a table
  return "the instance has no samples";
}

// Captures the samples: the state of the table says from then on that they
// are captured, or what is wrong with them. "The state of the data source is
// captured on the first call to the table model function. Any change after
// this point is ignored.": samples that are no table stay none, and what is
// left of them here is not looked at again.
static void tm_capture(TmTable *t, double *tab) {
  const uint32_t width = t->width;
  for (size_t i = 0; i < (size_t)t->cap * width; i++) {
    if (!(t->rows[i] - t->rows[i] == 0.0)) {
      tab[TM_STATE] = 2.0 + TM_NOT_FINITE;
      return;
    }
  }
  tm_sort(t->rows, t->cap, width);
  uint32_t m = 1;
  for (uint32_t i = 1; i < t->cap; i++) {
    const double *row = TM_ROW(t, i);
    const double *kept = TM_ROW(t, m - 1);
    if (tm_less(kept, row, t->ndim)) {
      if (m != i) {
        for (uint32_t c = 0; c < width; c++) {
          TM_ROW(t, m)[c] = row[c];
        }
      }
      m++;
    } else if (kept[t->ndim] != row[t->ndim]) {
      // "If there are two or more data points with the same independent
      // values but different dependent values then an error is generated."
      tab[TM_STATE] = 2.0 + TM_TWICE;
      return;
    }
  }
  if (tm_prepare(t, 0, 0, m)) {
    tab[TM_STATE] = 2.0 + TM_FEW;
    return;
  }
  tab[TM_COUNT] = m;
  tab[TM_STATE] = 1.0;
}

// what is wrong with pairs that are no table of noise
#define TN_NONE 0
#define TN_TWICE 1
#define TN_NOT_FINITE 2
#define TN_NEGATIVE 3
#define TN_LOG_FREQ 4
#define TN_LOG_POWER 5
static const char *const TN_BAD[] = {
    "there is no pair of a frequency and a power",
    "a frequency is there twice",
    "a value is not a finite number",
    "a frequency is negative",
    "a frequency of 0 has no logarithm",
    "a negative power has no logarithm",
};

static const char *tn_bad(double state) {
  for (uint32_t k = 0; k < sizeof(TN_BAD) / sizeof(TN_BAD[0]); k++) {
    if (state == 2.0 + k) {
      return TN_BAD[k];
    }
  }
  return "the instance has no pairs";
}

// Captures the n pairs of a frequency and a power of noise_table(), or of
// noise_table_log() if `log`: state[TM_STATE] says from then on that they are
// captured, or what is wrong with them. "Although the user is encouraged to
// specify each noise pair in order of ascending frequency, the simulator shall
// internally sort the pairs into ascending frequency if required. Each
// frequency value must be unique."
static void tn_capture(double *rows, uint32_t n, uint32_t log, double *state) {
  if (n == 0) {
    state[TM_STATE] = 2.0 + TN_NONE;
    return;
  }
  for (size_t i = 0; i < (size_t)n * 2; i++) {
    if (!(rows[i] - rows[i] == 0.0)) {
      state[TM_STATE] = 2.0 + TN_NOT_FINITE;
      return;
    }
  }
  tm_sort(rows, n, 2);
  if (rows[0] < 0.0) {
    state[TM_STATE] = 2.0 + TN_NEGATIVE;
    return;
  }
  for (uint32_t i = 1; i < n; i++) {
    if (rows[2 * (size_t)i] == rows[2 * (size_t)i - 2]) {
      state[TM_STATE] = 2.0 + TN_TWICE;
      return;
    }
  }
  if (log) {
    if (rows[0] == 0.0) {
      state[TM_STATE] = 2.0 + TN_LOG_FREQ;
      return;
    }
    for (uint32_t i = 0; i < n; i++) {
      if (rows[2 * (size_t)i + 1] < 0.0) {
        state[TM_STATE] = 2.0 + TN_LOG_POWER;
        return;
      }
    }
  }
  state[TM_COUNT] = n;
  state[TM_STATE] = 1.0;
}

// The Taylor coefficients at the inputs x of the interpolant of the samples
// lo..hi, which have the same values of the inputs before k, as a function of
// the inputs from k on: out[0..stride[k]). ws is what the look-up needs for the
// inputs from k on. Returns 1 for an input beyond an end that has E.
static int tm_node(TmTable *t, uint32_t k, uint32_t lo, uint32_t hi,
                   const double *x, double *out, double *ws) {
  if (k == t->ndim) {
    out[0] = TM_ROW(t, lo)[k];
    return 0;
  }
  const uint32_t c = t->ctrl[k];
  const uint32_t interp = TM_INTERP(c);
  const uint32_t S = t->stride[k + 1];
  const double xk = x[k];
  const double first = TM_ROW(t, lo)[k], last = TM_ROW(t, hi - 1)[k];
  const int below = xk < first, above = xk > last;
  double *next = ws + t->wsize[k];

  if ((below && TM_LOW(c) == TM_ERROR) || (above && TM_HIGH(c) == TM_ERROR)) {
    // "With this method, an extrapolation error is reported if the
    // $table_model function is requested to evaluate a point beyond the
    // interpolation region."
    t->err_dim = k;
    t->err_x = xk;
    t->err_lo = first;
    t->err_hi = last;
    return 1;
  }
  if ((below && TM_LOW(c) == TM_CONSTANT) ||
      (above && TM_HIGH(c) == TM_CONSTANT)) {
    // "The constant extrapolation method returns the table endpoint value."
    uint32_t p = below ? lo : tm_lower(t, k, lo, hi, last);
    uint32_t q = below ? tm_upper(t, k, lo, hi, first) : hi;
    if (tm_node(t, k + 1, p, q, x, out, next)) {
      return 1;
    }
    for (uint32_t i = S; i < t->stride[k]; i++) {
      out[i] = 0.0;
    }
    return 0;
  }

  if (interp == TM_CUBIC || interp == TM_QUADRATIC) {
    if (k + 1 == t->ndim) {
      if (interp == TM_CUBIC) {
        tm_cubic_at(TM_ROW(t, lo) + k, t->width, TM_ROW(t, lo) + t->ndim,
                    t->width, hi - lo, t->aux + lo, xk, out, 1);
      } else {
        tm_quadratic_at(TM_ROW(t, lo) + k, t->width, TM_ROW(t, lo) + t->ndim,
                        t->width, hi - lo, t->aux + lo, xk, out, 1);
      }
      return 0;
    }
    // "Cubic spline interpolation generates a spline for each isoline being
    // interpolated.": the spline through what every isoline has at the inner
    // inputs, one for each of the coefficients. M is its second derivatives
    // or, for a quadratic one, its slopes.
    double *lines = ws;
    double *ts = ws + (size_t)t->lines[k] * S;
    double *M = ts + t->lines[k];
    double *cc = M + t->lines[k];
    uint32_t m = 0;
    for (uint32_t p = lo, q; p < hi; p = q, m++) {
      q = tm_upper(t, k, p, hi, TM_ROW(t, p)[k]);
      ts[m] = TM_ROW(t, p)[k];
      if (tm_node(t, k + 1, p, q, x, lines + (size_t)m * S, next)) {
        return 1;
      }
    }
    for (uint32_t i = 0; i < S; i++) {
      if (interp == TM_CUBIC) {
        tm_spline(ts, 1, lines + i, S, m, TM_LOW(c), TM_HIGH(c), M, cc);
        tm_cubic_at(ts, 1, lines + i, S, m, M, xk, out + i, S);
      } else {
        tm_quadratic(ts, 1, lines + i, S, m, TM_LOW(c), TM_HIGH(c), M);
        tm_quadratic_at(ts, 1, lines + i, S, m, M, xk, out + i, S);
      }
    }
    return 0;
  }

  // the isoline `a` at or below the input and the next one `b`; beyond an end
  // the two isolines at that end
  uint32_t p = tm_upper(t, k, lo, hi, xk);
  uint32_t a_lo, a_hi, b_lo, b_hi;
  if (p == lo) {
    a_lo = lo;
    a_hi = tm_upper(t, k, lo, hi, first);
    b_lo = a_hi;
    b_hi = tm_upper(t, k, b_lo, hi, TM_ROW(t, b_lo)[k]);
  } else if (p == hi) {
    b_lo = tm_lower(t, k, lo, hi, last);
    b_hi = hi;
    a_hi = b_lo;
    a_lo = tm_lower(t, k, lo, a_hi, TM_ROW(t, a_hi - 1)[k]);
  } else {
    b_lo = p;
    b_hi = tm_upper(t, k, p, hi, TM_ROW(t, p)[k]);
    a_hi = p;
    a_lo = tm_lower(t, k, lo, p, TM_ROW(t, p - 1)[k]);
  }
  const double ta = TM_ROW(t, a_lo)[k], tb = TM_ROW(t, b_lo)[k];

  if (interp == TM_CLOSEST) {
    // "The closest point lookup algorithm returns the closest point in the
    // specified dimension. When the lookup ordinate is equidistant from two
    // bracketing samples the function snaps away from zero."
    // Beyond an end it is the isoline at that end, also for an infinite input,
    // which is as far from one sample as from the next.
    double da = fabs(xk - ta), db = fabs(xk - tb);
    int upper = db < da || (db == da && fabs(tb) >= fabs(ta));
    if (above || (!below && upper)) {
      return tm_node(t, k + 1, b_lo, b_hi, x, out, next);
    }
    return tm_node(t, k + 1, a_lo, a_hi, x, out, next);
  }

  double *la = ws, *lb = ws + S;
  if (tm_node(t, k + 1, a_lo, a_hi, x, la, next) ||
      tm_node(t, k + 1, b_lo, b_hi, x, lb, next)) {
    return 1;
  }
  const double h = tb - ta;
  const double w = (xk - ta) / h;
  for (uint32_t i = 0; i < S; i++) {
    double d = lb[i] - la[i];
    out[i] = la[i] + d * w;
    out[S + i] = d / h;
  }
  return 0;
}

// A fatal error of a table: `msg` is from malloc() or NULL
static void tm_fatal(void *handle, uint32_t *flags, char *msg) {
  *flags |= EVAL_RET_FLAG_FATAL;
  if (msg == NULL) {
    osdi_log(handle, "$table_model: fatal error %s",
             LOG_LVL_FATAL | LOG_FMT_ERR);
  } else {
    osdi_log(handle, msg, LOG_LVL_FATAL);
  }
}

#define TM_MSG_LEN 384

// The values `v` of the arrays at `off` of the table, eight at most, while the
// samples are not captured. The set-up of the instance says when they are not:
// always for samples that are made of parameters and the temperature, and else
// when the instance starts afresh.
double table_store(double *tab, uint32_t off, uint32_t count, double tok,
                   double v0, double v1, double v2, double v3, double v4,
                   double v5, double v6, double v7) {
  if (tab[TM_STATE] == 0.0) {
    const double v[8] = {v0, v1, v2, v3, v4, v5, v6, v7};
    for (uint32_t i = 0; i < count; i++) {
      tab[off + i] = v[i];
    }
  }
  return tok;
}

// An input of the next look-up
double table_input(double *tab, uint32_t off, double tok, double x) {
  tab[off] = x;
  return tok;
}

// A look-up without a value, for the reason `what`: a fatal error of the call
// that `where` names. The coefficients of an earlier look-up are not of this
// one.
static void tm_no_value(const TmTable *t, double *out, void *handle,
                        uint32_t *flags, const char *where, const char *what) {
  for (uint32_t i = 0; i < t->stride[0]; i++) {
    out[i] = 0.0;
  }
  size_t len = strlen(where) + strlen(what) + 32;
  char *msg = malloc(len);
  if (msg != NULL) {
    snprintf(msg, len, "$table_model, %s: %s\n", where, what);
  }
  tm_fatal(handle, flags, msg);
}

#define TM_SHOW_LEN 40

// The number x for a message, with the fewest digits that are x again when
// they are read, and six if that is enough: an input that is a little beyond
// an end is not shown as the end. It is defined behind the functions that
// write and read a number, at the end.
static void tm_show(char *buf, double x);

// The look-up in the `count` samples of the table for the inputs x: leaves the
// coefficients in `out`. ws is what the look-up needs besides.
static void tm_look_up(TmTable *t, uint32_t count, const double *x, double *out,
                       double *ws, void *handle, uint32_t *flags,
                       const char *where) {
  for (uint32_t k = 0; k < t->ndim; k++) {
    if (x[k] != x[k]) {
      // an input that is no number: neither is the value
      for (uint32_t i = 0; i < t->stride[0]; i++) {
        out[i] = x[k];
      }
      return;
    }
  }
  if (tm_node(t, 0, 0, count, x, out, ws)) {
    for (uint32_t i = 0; i < t->stride[0]; i++) {
      out[i] = 0.0;
    }
    size_t len = strlen(where) + TM_MSG_LEN;
    char *msg = malloc(len);
    if (msg != NULL) {
      char at[TM_SHOW_LEN], lo[TM_SHOW_LEN], hi[TM_SHOW_LEN];
      tm_show(at, t->err_x);
      tm_show(lo, t->err_lo);
      tm_show(hi, t->err_hi);
      snprintf(msg, len,
               "$table_model, %s: input %u is %s, beyond the samples %s to %s "
               "at an end that has E in the control string\n",
               where, t->err_dim + 1, at, lo, hi);
    }
    tm_fatal(handle, flags, msg);
  }
}

// The look-up: captures the samples if they are not, and leaves the
// coefficients for table_coeff(). `total` is the size of the block, `n` the
// number of samples of the arrays, `ctrl` has for each of the `ndim` inputs how
// it is interpolated and what holds beyond its ends, and `where` names the
// call for a message.
double table_locate(double *tab, uint32_t total, uint32_t n, uint32_t ndim,
                    const uint32_t *ctrl, void *handle, uint32_t *flags,
                    const char *where, double tok) {
  TmTable t;
  uint32_t size = tm_layout(&t, tab, n, ndim, ctrl);
  double *out = tab + TM_HEAD;
  const double *x = out + t.stride[0];
  const char *what = NULL;
  if (size != total) {
    what = "the storage has another size than the compiler gave it";
  } else {
    if (tab[TM_STATE] == 0.0) {
      tm_capture(&t, tab);
    }
    if (tab[TM_STATE] != 1.0) {
      what = tm_bad(tab[TM_STATE]);
    }
  }
  if (what != NULL) {
    tm_no_value(&t, out, handle, flags, where, what);
    return tok;
  }
  tm_look_up(&t, (uint32_t)tab[TM_COUNT], x, out, t.ws, handle, flags, where);
  return tok;
}

// A coefficient of the last look-up, or one of its inputs
double table_coeff(double *tab, uint32_t off, double tok) {
  (void)tok;
  return tab[off];
}

// $table_model with the samples in a file (Verilog-AMS 2023, 9.21.1)
//
// "A table of M dependent variables of dimension N are laid out in N+M columns
// in the file, with the independent variables appearing in the first N columns
// followed by the dependent variables in the remaining M columns." "Each
// sample point is separated by a newline and each column is separated by one
// or more spaces or tabs." A comment begins with '#' and goes on to the end of
// its line. "They may appear anywhere in the file. Blank lines are ignored.
// The numbers shall be real or integer."
//
// The module reads the file itself, at the first call of an instance: "The
// state of the data source is captured on the first call to the table model
// function. Any change after this point is ignored." What it reads is not in
// the instance: the instances of a library share the samples that a call reads
// from a file, as a TmFile. An instance has a pointer to it at [TM_COUNT], and
// 1 at [TM_STATE] once it has one. The samples of a TmFile do not change and
// it is never freed: an instance that has it may live as long as the library.
//
// An instance reads the file again where the simulator starts it afresh (the
// set-up then has 0 for [TM_STATE]) and where the call has another name than
// the one of its TmFile, which a string parameter that the simulator changes
// brings about. The file is then read, and it is the TmFile of before if its
// bytes are the same.
//
// The instances that a simulator sets up one after the other, before one of
// them looks a value up, read the file once. The set-ups of the instances of a
// module are counted (table_setup()), and the set-up of an instance that
// starts afresh leaves at [TM_COUNT] where the count is. A TmFile has the
// count at which the file was read or was found to be what it has: while no
// instance is set up, it is the file for a first call.

typedef struct TmFile {
  struct TmFile *next;
  // The file: its name, what could not be done with it (TM_NO_FILE, ...) and,
  // if it was read, the number of its bytes and their hash
  char *name;
  uint32_t failed;
  uint64_t len, hash;
  // How the call reads it: the inputs and the columns of the file, one for each
  // input and that of the value
  uint32_t ndim;
  uint32_t ctrl[TM_MAX_DIM];
  uint32_t cols[TM_MAX_DIM + 1];
  // What is wrong with the samples, NULL if they are a table
  char *msg;
  // The samples: `cap` in the file, `count` without those that are there twice
  uint32_t cap, count;
  double *rows;
  double *aux;
  uint32_t lines[TM_MAX_DIM];
  // The count of set-ups (*setups) at which the file was what this is, the
  // last time that an instance read it; NULL if no count was known
  const uint64_t *setups;
  uint64_t stamp;
} TmFile;

#define TM_NO_FILE 1
#define TM_NO_READ 2

// The files that the instances of this part of the library have read. Threads
// may evaluate instances at the same time: one at a time looks at the list.
static TmFile *tm_files;
static int tm_files_busy;

static void tm_files_lock(void) {
  while (__atomic_exchange_n(&tm_files_busy, 1, __ATOMIC_ACQUIRE)) {
  }
}

static void tm_files_unlock(void) {
  __atomic_store_n(&tm_files_busy, 0, __ATOMIC_RELEASE);
}

// The number of set-ups of the instances of the module whose set-up this part
// of the library has
static uint64_t tm_setups;

// The set-up of an instance of a module that has a table in a file: counts it
// and returns where the count is
void *table_setup(void) {
  __atomic_add_fetch(&tm_setups, 1, __ATOMIC_RELAXED);
  return &tm_setups;
}

// The bytes of the file: NULL with *failed TM_NO_FILE or TM_NO_READ if the
// file cannot be opened or read, and with 0 if there is no memory for them
static char *tm_read(const char *name, size_t *len, uint32_t *failed) {
  *len = 0;
  *failed = 0;
  FILE *file = fopen(name, "rb");
  if (file == NULL) {
    *failed = TM_NO_FILE;
    return NULL;
  }
  size_t cap = 1 << 16, n = 0;
  char *text = malloc(cap);
  while (text != NULL) {
    n += fread(text + n, 1, cap - n, file);
    if (n < cap) {
      break;
    }
    cap *= 2;
    char *more = realloc(text, cap);
    if (more == NULL) {
      free(text);
    }
    text = more;
  }
  if (text != NULL && ferror(file)) {
    free(text);
    text = NULL;
    *failed = TM_NO_READ;
  }
  fclose(file);
  *len = n;
  return text;
}

// A hash of the bytes of a file, eight of them at a time. Each step is one to
// one in what it takes in: files that differ in one place have another hash.
static uint64_t tm_hash(const char *text, size_t len) {
  uint64_t hash = 14695981039346656037ull;
  size_t i = 0;
  for (; i + 8 <= len; i += 8) {
    uint64_t word;
    memcpy(&word, text + i, 8);
    hash = (hash ^ word) * 0x9E3779B97F4A7C15ull;
    hash ^= hash >> 32;
  }
  for (; i < len; i++) {
    hash = (hash ^ (unsigned char)text[i]) * 1099511628211ull;
  }
  return hash;
}

#define TM_NUM_LEN 64

// The number that the n characters at s are, or 0 if they are none. It is
// defined behind the scanner of $sscanf, which reads it.
static int tm_number(const char *s, size_t n, double *val);

static int tm_blank(char c) {
  return c == ' ' || c == '\t' || c == '\r' || c == '\f' || c == '\v';
}

#define TM_WHAT_LEN 224

// Reads the samples of the call from the `len` bytes of the file into f->rows.
// Returns 0, or 1 with what is wrong in `what`; 2 if there is no memory.
static int tm_parse(TmFile *f, const char *text, size_t len, char *what) {
  const uint32_t width = f->ndim + 1;
  const int noise = (f->ctrl[0] & TM_NOISE) != 0;
  // the number of columns that the call needs: one more than the last one
  uint64_t need = 0;
  for (uint32_t j = 0; j < width; j++) {
    if (f->cols[j] >= need) {
      need = (uint64_t)f->cols[j] + 1;
    }
  }
  // the most samples: what an instance can keep of the arrays of a call
  const size_t most = ((size_t)1 << 27) / (width + 2);
  size_t room = 0, n = 0;
  uint32_t line = 0, ncol = 0;
  size_t pos = 0;
  // the mark that an editor may put at the start of a file of UTF-8
  if (len >= 3 && (unsigned char)text[0] == 0xEF &&
      (unsigned char)text[1] == 0xBB && (unsigned char)text[2] == 0xBF) {
    pos = 3;
  }
  while (pos < len) {
    line++;
    double row[TM_MAX_DIM + 1];
    uint32_t col = 0;
    for (;;) {
      while (pos < len && tm_blank(text[pos])) {
        pos++;
      }
      if (pos == len || text[pos] == '\n' || text[pos] == '#') {
        break;
      }
      size_t start = pos;
      while (pos < len && !tm_blank(text[pos]) && text[pos] != '\n' &&
             text[pos] != '#') {
        pos++;
      }
      for (uint32_t j = 0; j < width; j++) {
        if (f->cols[j] == col &&
            !tm_number(text + start, pos - start, &row[j])) {
          // what stands there, as far as a message can show it
          char shown[41];
          size_t m = 0;
          for (; m < 40 && start + m < pos; m++) {
            char c = text[start + m];
            shown[m] = c >= ' ' && c <= '~' ? c : '?';
          }
          shown[m] = 0;
          snprintf(what, TM_WHAT_LEN, "line %u: '%s' is no number", line,
                   shown);
          return 1;
        }
      }
      if (col != UINT32_MAX) {
        col++;
      }
    }
    while (pos < len && text[pos] != '\n') {
      pos++;
    }
    pos++;
    if (col == 0) {
      continue;
    }
    if (noise && col != 2) {
      // "Each frequency / power pair shall be separated by a newline and the
      // numbers in the pair shall be separated by one or more spaces or tabs."
      snprintf(what, TM_WHAT_LEN,
               "line %u has %u column%s, and a pair is a frequency and a power",
               line, col, col == 1 ? "" : "s");
      return 1;
    }
    if (n == 0) {
      ncol = col;
      if (ncol < need) {
        snprintf(what, TM_WHAT_LEN,
                 "line %u has %u column%s and the call reads the column %llu",
                 line, ncol, ncol == 1 ? "" : "s", (unsigned long long)need);
        return 1;
      }
    } else if (col != ncol) {
      // "thus keeping the input data as a set of data rows all with the same
      // number of points"
      snprintf(what, TM_WHAT_LEN,
               "line %u has %u column%s and the lines before it have %u", line,
               col, col == 1 ? "" : "s", ncol);
      return 1;
    }
    if (n == most) {
      snprintf(what, TM_WHAT_LEN, "it has more than %u samples",
               (uint32_t)most);
      return 1;
    }
    if (n == room) {
      room = room == 0 ? 256 : 2 * room;
      double *more = realloc(f->rows, room * width * sizeof(double));
      if (more == NULL) {
        return 2;
      }
      f->rows = more;
    }
    for (uint32_t j = 0; j < width; j++) {
      f->rows[n * width + j] = row[j];
    }
    n++;
  }
  if (n == 0) {
    snprintf(what, TM_WHAT_LEN, noise ? "it has no pair" : "it has no samples");
    return 1;
  }
  f->cap = (uint32_t)n;
  return 0;
}

// What the call reads from the file with the bytes `text`, or what is wrong
// with it: NULL if there is no memory
static TmFile *tm_file_new(const char *name, const char *text, size_t len,
                           uint64_t hash, uint32_t failed, uint32_t ndim,
                           const uint32_t *ctrl, const uint32_t *cols) {
  TmFile *f = malloc(sizeof(TmFile));
  size_t name_len = strlen(name);
  char *copy = malloc(name_len + 1);
  size_t msg_len = name_len + TM_WHAT_LEN + 32;
  char *msg = malloc(msg_len);
  if (f == NULL || copy == NULL || msg == NULL) {
    free(f);
    free(copy);
    free(msg);
    return NULL;
  }
  memcpy(copy, name, name_len + 1);
  f->next = NULL;
  f->name = copy;
  f->failed = failed;
  f->len = len;
  f->hash = hash;
  f->ndim = ndim;
  for (uint32_t k = 0; k < ndim; k++) {
    f->ctrl[k] = ctrl[k];
    f->lines[k] = 0;
  }
  for (uint32_t j = 0; j <= ndim; j++) {
    f->cols[j] = cols[j];
  }
  f->msg = msg;
  f->cap = 0;
  f->count = 0;
  f->rows = NULL;
  f->aux = NULL;
  f->setups = NULL;
  f->stamp = 0;

  char what[TM_WHAT_LEN];
  int bad = 1;
  if (failed == TM_NO_FILE) {
    snprintf(what, TM_WHAT_LEN, "it cannot be opened");
  } else if (failed == TM_NO_READ) {
    snprintf(what, TM_WHAT_LEN, "it cannot be read");
  } else {
    bad = tm_parse(f, text, len, what);
  }
  if (bad == 0 && (ctrl[0] & TM_NOISE)) {
    double state[TM_HEAD] = {0.0, 0.0};
    tn_capture(f->rows, f->cap, ctrl[0] & TM_NOISE_LOG, state);
    if (state[TM_STATE] == 1.0) {
      f->count = f->cap;
    } else {
      snprintf(what, TM_WHAT_LEN, "%s", tn_bad(state[TM_STATE]));
      bad = 1;
    }
  } else if (bad == 0) {
    TmTable t;
    tm_shape(&t, 0, ndim, f->ctrl);
    t.cap = f->cap;
    t.rows = f->rows;
    const size_t numbers = tm_spline_numbers(TM_INTERP(ctrl[ndim - 1]));
    if (numbers != 0) {
      f->aux = malloc(numbers * (size_t)f->cap * sizeof(double));
      bad = f->aux == NULL ? 2 : 0;
    }
    t.aux = f->aux;
    if (bad == 0) {
      double state[TM_HEAD] = {0.0, 0.0};
      tm_capture(&t, state);
      if (state[TM_STATE] == 1.0) {
        f->count = (uint32_t)state[TM_COUNT];
        // what a look-up needs for the splines through isolines
        uint64_t room = 0;
        for (uint32_t k = 0; k < ndim; k++) {
          f->lines[k] = t.lines[k];
          const uint32_t spline = tm_spline_numbers(TM_INTERP(ctrl[k]));
          if (k + 1 < ndim && spline != 0) {
            room += (uint64_t)t.lines[k] * (t.stride[k + 1] + 1 + spline);
          }
        }
        if (room > ((uint64_t)1 << 27)) {
          snprintf(what, TM_WHAT_LEN,
                   "a spline through its isolines needs more than 2^27 "
                   "numbers");
          bad = 1;
        }
      } else {
        snprintf(what, TM_WHAT_LEN, "%s", tm_bad(state[TM_STATE]));
        bad = 1;
      }
    }
  }
  if (bad == 0) {
    free(f->msg);
    f->msg = NULL;
    return f;
  }
  free(f->rows);
  free(f->aux);
  f->rows = NULL;
  f->aux = NULL;
  if (bad == 2) {
    free(f->name);
    free(f->msg);
    free(f);
    return NULL;
  }
  snprintf(f->msg, msg_len, "the file '%s': %s", name, what);
  return f;
}

// Whether the TmFile is of this call for the file `name`
static int tm_same_call(const TmFile *f, const char *name, uint32_t ndim,
                        const uint32_t *ctrl, const uint32_t *cols) {
  if (f->ndim != ndim || strcmp(f->name, name) != 0) {
    return 0;
  }
  int same = f->cols[ndim] == cols[ndim];
  for (uint32_t k = 0; k < ndim; k++) {
    same = same && f->ctrl[k] == ctrl[k] && f->cols[k] == cols[k];
  }
  return same;
}

// What the call reads from the file `name`: NULL if there is no memory.
// `setups` is where the set-ups of the instances are counted, NULL if the
// instance does not know. The file is not read if an instance has read it
// since the last set-up of one: it is then what that instance read.
static TmFile *tm_file(const char *name, uint32_t ndim, const uint32_t *ctrl,
                       const uint32_t *cols, const uint64_t *setups) {
  TmFile *f;
  uint64_t now = 0;
  if (setups != NULL) {
    now = __atomic_load_n(setups, __ATOMIC_RELAXED);
    tm_files_lock();
    for (f = tm_files; f != NULL; f = f->next) {
      if (f->setups == setups && f->stamp == now &&
          tm_same_call(f, name, ndim, ctrl, cols)) {
        break;
      }
    }
    tm_files_unlock();
    if (f != NULL) {
      return f;
    }
  }
  size_t len;
  uint32_t failed;
  char *text = tm_read(name, &len, &failed);
  if (text == NULL && failed == 0) {
    return NULL;
  }
  uint64_t hash = text == NULL ? 0 : tm_hash(text, len);
  tm_files_lock();
  for (f = tm_files; f != NULL; f = f->next) {
    if (f->failed == failed && f->len == len && f->hash == hash &&
        tm_same_call(f, name, ndim, ctrl, cols)) {
      break;
    }
  }
  if (f == NULL) {
    f = tm_file_new(name, text, len, hash, failed, ndim, ctrl, cols);
    if (f != NULL) {
      f->next = tm_files;
      tm_files = f;
    }
  }
  if (f != NULL && setups != NULL) {
    f->setups = setups;
    f->stamp = now;
  }
  tm_files_unlock();
  free(text);
  return f;
}

// What the instance with the block `tab` has of the file `name` for a call:
// reads the file if the instance has not, or has it under another name. NULL
// if there is no memory.
static TmFile *tm_instance_file(double *tab, const char *name, uint32_t ndim,
                                const uint32_t *ctrl, const uint32_t *cols) {
  if (name == NULL) {
    name = "";
  }
  TmFile *f = NULL;
  // where the set-ups are counted: what the set-up of an instance that starts
  // afresh left, and nothing in an instance whose memory is zero
  const uint64_t *setups = NULL;
  if (tab[TM_STATE] != 0.0) {
    memcpy(&f, tab + TM_COUNT, sizeof(f));
    if (f == NULL || strcmp(f->name, name) != 0) {
      tab[TM_STATE] = 0.0;
    }
  } else {
    memcpy(&setups, tab + TM_COUNT, sizeof(setups));
  }
  if (tab[TM_STATE] == 0.0) {
    f = tm_file(name, ndim, ctrl, cols, setups);
    if (f == NULL) {
      return NULL;
    }
    memcpy(tab + TM_COUNT, &f, sizeof(f));
    tab[TM_STATE] = 1.0;
  }
  return f;
}

// The look-up in the samples of the file `name`: reads the file if the
// instance has not, and leaves the coefficients for table_coeff(). `total` is
// the size of the block of the instance, `ctrl` has for each of the `ndim`
// inputs how it is interpolated and what holds beyond its ends, `cols` the
// column of the file for each input and that of the value, counted from 0,
// and `where` names the call for a message.
double table_locate_file(double *tab, uint32_t total, uint32_t ndim,
                         const uint32_t *ctrl, const uint32_t *cols,
                         void *handle, uint32_t *flags, const char *where,
                         double tok, const char *name) {
  TmTable t;
  uint32_t size = tm_layout(&t, tab, 0, ndim, ctrl);
  double *out = tab + TM_HEAD;
  const double *x = out + t.stride[0];
  if (size != total) {
    tm_no_value(&t, out, handle, flags, where,
                "the storage has another size than the compiler gave it");
    return tok;
  }
  TmFile *f = tm_instance_file(tab, name, ndim, ctrl, cols);
  if (f == NULL) {
    tm_no_value(&t, out, handle, flags, where,
                "no memory for the samples of the file");
    return tok;
  }
  if (f->msg != NULL) {
    tm_no_value(&t, out, handle, flags, where, f->msg);
    return tok;
  }
  t.cap = f->cap;
  t.rows = f->rows;
  t.aux = f->aux;
  // A spline through isolines needs room for each of them, which the instance
  // does not have: the number of isolines is that of the file
  size_t more = 0;
  for (uint32_t k = 0; k + 1 < ndim; k++) {
    const uint32_t spline = tm_spline_numbers(TM_INTERP(ctrl[k]));
    if (spline != 0) {
      t.lines[k] = f->lines[k];
      t.wsize[k] = f->lines[k] * (t.stride[k + 1] + 1 + spline);
      more = 1;
    }
  }
  double *ws = t.ws;
  if (more) {
    size_t room = 0;
    for (uint32_t k = 0; k < ndim; k++) {
      room += t.wsize[k];
    }
    ws = malloc(room * sizeof(double));
    if (ws == NULL) {
      tm_no_value(&t, out, handle, flags, where, "no memory for the look-up");
      return tok;
    }
  }
  tm_look_up(&t, f->count, x, out, ws, handle, flags, where);
  if (more) {
    free(ws);
  }
  return tok;
}

// noise_table() and noise_table_log() (Verilog-AMS 2023, 4.6.4.3 and 4.6.4.4)
//
// "The noise_table() function interpolates a set of values to model a process
// where the spectral density of the noise varies as a piecewise linear
// function of frequency." "When the input is a vector it contains pairs of
// real numbers: the first number in each pair is the frequency in Hertz and
// the second is the power." "When the input is a file name, the indicated
// file will contain the frequency / power pairs."
//
// An instance keeps the pairs of a call as it keeps the samples of a table
// with one input: table_store() writes those of a vector, and
// table_noise_locate() captures them, at the set-up of the instance or in an
// evaluation, where a message has a way to the simulator. The pairs of a file
// are a TmFile. table_noise() looks a frequency up, for the function of the
// module that loads the densities of its noise sources.

// the pairs of a file, and those of noise_table_log(): `kind` of table_noise()
#define TN_LOG 1u
#define TN_FILE 2u

// how the frequency is looked up: see TM_NOISE
static uint32_t tn_ctrl(uint32_t log) {
  return TM_LINEAR | TM_NOISE | (log ? TM_NOISE_LOG : 0u);
}

// A fatal error of the call that `where` names
static void tn_fatal(void *handle, uint32_t *flags, uint32_t log,
                     const char *where, const char *what) {
  const char *fun = log ? "noise_table_log" : "noise_table";
  size_t len = strlen(fun) + strlen(where) + strlen(what) + 16;
  char *msg = malloc(len);
  if (msg != NULL) {
    snprintf(msg, len, "%s, %s: %s\n", fun, where, what);
  }
  tm_fatal(handle, flags, msg);
}

// Captures the `n` pairs that table_store() wrote, if they are not captured.
// `total` is the size of the block, and `where` names the call for a message.
// Returns 1, and 0 with a fatal error for pairs that are no table.
double table_noise_locate(double *tab, uint32_t total, uint32_t n, uint32_t log,
                          void *handle, uint32_t *flags, const char *where,
                          double tok) {
  (void)tok;
  TmTable t;
  const uint32_t ctrl = tn_ctrl(log);
  const char *what = NULL;
  if (tm_layout(&t, tab, n, 1, &ctrl) != total) {
    what = "the storage has another size than the compiler gave it";
  } else {
    if (tab[TM_STATE] == 0.0) {
      tn_capture(t.rows, n, log, tab);
    }
    if (tab[TM_STATE] != 1.0) {
      what = tn_bad(tab[TM_STATE]);
    }
  }
  if (what != NULL) {
    tn_fatal(handle, flags, log, where, what);
    return 0.0;
  }
  return 1.0;
}

// The pairs of the file `name`: reads the file if the instance has not.
// "Each frequency / power pair shall be separated by a newline and the numbers
// in the pair shall be separated by one or more spaces or tabs." A comment
// begins with '#' and ends with its line. Returns 1, and 0 with a fatal error
// for a file that has no table.
double table_noise_locate_file(double *tab, uint32_t total, uint32_t log,
                               void *handle, uint32_t *flags, const char *where,
                               double tok, const char *name) {
  (void)tok;
  TmTable t;
  const uint32_t ctrl = tn_ctrl(log);
  // the frequency, then the power
  const uint32_t cols[2] = {0, 1};
  if (tm_layout(&t, tab, 0, 1, &ctrl) != total) {
    tn_fatal(handle, flags, log, where,
             "the storage has another size than the compiler gave it");
    return 0.0;
  }
  const TmFile *f = tm_instance_file(tab, name, 1, &ctrl, cols);
  if (f == NULL) {
    tn_fatal(handle, flags, log, where, "no memory for the pairs of the file");
    return 0.0;
  }
  if (f->msg != NULL) {
    tn_fatal(handle, flags, log, where, f->msg);
    return 0.0;
  }
  return 1.0;
}

// The power at the frequency `freq` of the pairs that the instance keeps in
// `tab`: those of a vector, or those of a file if `kind` has TN_FILE. 0 if the
// pairs are not captured or are no table.
//
// "noise_table() performs piecewise linear interpolation to compute the power
// spectral density generated by the function at each frequency between the
// lowest and highest frequency in the set of values. For frequencies lower
// than the lowest frequency in the value set, noise_table() returns the power
// specified for the lowest frequency, and for frequencies higher than the
// highest frequency, noise_table() returns the power specified for the
// highest frequency."
//
// noise_table_log(), with TN_LOG: "the noise power shall be computed using the
// two pairs (f1,p1) and (f2,p2) in the input (whether an array or file), where
// f1 is the largest frequency value in the input data less than f and f2 is
// the smallest frequency larger than f (that is, f1 < f < f2); the noise power
// P is computed as: P = pow(10, log(p1) + (log(p2)-log(p1)) *
// (log(f)-log(f1)) / (log(f2)-log(f1)) )". A power of 0 has no logarithm:
// between such a pair and the next one the power is 0, which is where the
// formula goes as that power goes to 0.
double table_noise(double *tab, uint32_t kind, double freq) {
  if (tab[TM_STATE] != 1.0) {
    return 0.0;
  }
  const double *rows;
  uint32_t m;
  if (kind & TN_FILE) {
    const TmFile *f;
    memcpy(&f, tab + TM_COUNT, sizeof(f));
    if (f == NULL || f->msg != NULL) {
      return 0.0;
    }
    rows = f->rows;
    m = f->count;
  } else {
    // where the pairs begin does not depend on how many there are
    TmTable t;
    const uint32_t ctrl = tn_ctrl(kind & TN_LOG);
    tm_layout(&t, tab, 0, 1, &ctrl);
    rows = t.rows;
    m = (uint32_t)tab[TM_COUNT];
  }
  if (m == 0) {
    return 0.0;
  }
  // also for a frequency that is no number
  if (!(freq > rows[0])) {
    return rows[1];
  }
  if (freq >= rows[2 * (size_t)(m - 1)]) {
    return rows[2 * (size_t)(m - 1) + 1];
  }
  // the last pair at or below the frequency: there is one above it
  uint32_t lo = 0, hi = m - 1;
  while (hi - lo > 1) {
    uint32_t mid = lo + (hi - lo) / 2;
    if (rows[2 * (size_t)mid] <= freq) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  const double f1 = rows[2 * (size_t)lo], p1 = rows[2 * (size_t)lo + 1];
  const double f2 = rows[2 * (size_t)hi], p2 = rows[2 * (size_t)hi + 1];
  if (freq == f1) {
    return p1;
  }
  if (!(kind & TN_LOG)) {
    // the part of the way from f1 to f2 first: its product with a large
    // power is a number
    return p1 + (p2 - p1) * ((freq - f1) / (f2 - f1));
  }
  if (p1 == 0.0 || p2 == 0.0) {
    return 0.0;
  }
  return pow(10.0, log10(p1) + (log10(p2) - log10(p1)) *
                                   (log10(freq) - log10(f1)) /
                                   (log10(f2) - log10(f1)));
}

// The texts of `$swrite` and `$sformat` (Verilog-AMS 2023, 9.5.3). A string of a
// module is a pointer to its characters, and a variable holds it for as long as
// the instance lives: such a text needs memory that outlives the call that makes
// it. This part of the library owns that memory. Every text is in a table; a
// text that is there already is not kept twice, so a module that makes the same
// texts again and again takes no memory for them. Nothing is freed while the
// library is loaded: a string that a module, an instance or the simulator holds
// stays valid and unchanged. The memory of a module that never makes the same
// text twice grows without a limit.
//
// A text is one block: what the table needs, and the characters behind it.
typedef struct StrText {
  // the next text in the same place of the table
  struct StrText *next;
  uint64_t hash;
} StrText;

// The table: `str_places` lists of texts (a power of two, or 0 before the first
// text), and the number of texts in them
static StrText **str_table;
static size_t str_places;
static size_t str_count;

// The table is shared by the threads that evaluate instances of this part of
// the library: 1 while one of them works on it
static int str_busy;

static void str_lock(void) {
  while (__atomic_exchange_n(&str_busy, 1, __ATOMIC_ACQUIRE)) {
  }
}

static void str_unlock(void) {
  __atomic_store_n(&str_busy, 0, __ATOMIC_RELEASE);
}

// Room for a text of len characters, for str_intern. NULL if len is negative
// (the text could not be formatted) and without memory.
char *str_alloc(int len) {
  if (len < 0) {
    return NULL;
  }
  StrText *block = malloc(sizeof(StrText) + (size_t)len + 1);
  if (block == NULL) {
    return NULL;
  }
  char *text = (char *)(block + 1);
  text[0] = '\0';
  return text;
}

// The table with twice its places (64 at first). Without memory it stays as it
// is.
static void str_grow(void) {
  size_t places = str_places == 0 ? 64 : 2 * str_places;
  StrText **table = malloc(places * sizeof(StrText *));
  if (table == NULL) {
    return;
  }
  for (size_t i = 0; i < places; i++) {
    table[i] = NULL;
  }
  for (size_t i = 0; i < str_places; i++) {
    StrText *next;
    for (StrText *block = str_table[i]; block != NULL; block = next) {
      next = block->next;
      size_t at = block->hash & (places - 1);
      block->next = table[at];
      table[at] = block;
    }
  }
  free(str_table);
  str_table = table;
  str_places = places;
}

// The string of a module for the text `text` of str_alloc, into which `made`
// characters were written: the text itself, or the equal text that the table
// has already (`text` is freed then). The empty string if `text` is NULL, if
// `made` is negative (the text could not be formatted) and without memory for
// the table. A text ends at its first NUL character, as every string does.
const char *str_intern(char *text, int made) {
  if (text == NULL) {
    return "";
  }
  StrText *block = (StrText *)text - 1;
  if (made < 0) {
    free(block);
    return "";
  }
  // FNV-1a
  uint64_t hash = 14695981039346656037ull;
  for (const unsigned char *c = (const unsigned char *)text; *c != 0; c++) {
    hash = (hash ^ *c) * 1099511628211ull;
  }
  str_lock();
  if (str_count >= str_places) {
    str_grow();
  }
  if (str_places == 0) {
    str_unlock();
    free(block);
    return "";
  }
  size_t at = hash & (str_places - 1);
  for (StrText *other = str_table[at]; other != NULL; other = other->next) {
    if (other->hash == hash && strcmp((const char *)(other + 1), text) == 0) {
      str_unlock();
      free(block);
      return (const char *)(other + 1);
    }
  }
  block->hash = hash;
  block->next = str_table[at];
  str_table[at] = block;
  str_count++;
  str_unlock();
  return text;
}

// The text of a format of C and its values, made here and not by the C library
// (Verilog-AMS 2023, 9.4.3: "The format specifications in Table 9-23 are used
// for real numbers and have the full formatting capabilities available in the
// C language."). snprintf writes a real by the locale of the process that
// loaded the library: under a locale with a decimal comma 1.5 is "1,5" there.
// A task whose format has a real value calls fmt_text() in its place, so the
// text of a module is the same in every process, on every target and in every
// thread: the one that C defines under the C locale.
//
// fmt_text() takes what snprintf takes and returns what it returns, for the
// formats that the compiler makes:
//   %e %E %f %F %g %G   with the flags - + blank # 0, a field width and a
//                       precision (numbers or *)
//   %d %x %X %o %c %s   with flags, width and precision as C has them
//   %%
// A real is written with the exact digits of the double, rounded to nearest
// and a tie to the even digit, whatever the rounding mode of the thread is. A
// NaN has the sign of its sign bit. Nothing here calls the C library, reads the
// locale or uses memory but locals of a fixed size.
//
// The digits: a double is m * 2^e2 with an integer m below 2^53. With e2 >= 0
// it is an integer of at most 1024 bits, which is divided by 10^9 again and
// again. With e2 < 0 its integer part is m >> -e2 and its fraction is a number
// of -e2 bits (at most 1074), which is multiplied by 10^9 again and again: the
// bits above -e2 are the next nine digits. A fraction of k bits has at most k
// digits, so every double has at most 309 digits in front of the point and
// 1074 behind it.

// A function of the formatter: what is written as a loop here stays a loop,
// and is not made a call of strlen or memset, which a library may not have.
#define FM_OWN __attribute__((no_builtin))

#define FM_LEFT 1u
#define FM_PLUS 2u
#define FM_SPACE 4u
#define FM_ALT 8u
#define FM_ZERO 16u

// Where the text goes: at most cap characters are written, all are counted
typedef struct {
  char *out;
  size_t cap;
  uint64_t len;
} FmSink;

FM_OWN static void fm_put(FmSink *s, char c) {
  if (s->len < s->cap) {
    s->out[s->len] = c;
  }
  s->len++;
}

// n times the character c. Only what has room is written, so n may be as large
// as a width or a precision that a module gives with *.
FM_OWN static void fm_fill(FmSink *s, char c, uint64_t n) {
  uint64_t room = s->len < s->cap ? s->cap - s->len : 0;
  uint64_t w = n < room ? n : room;
  for (uint64_t i = 0; i < w; i++) {
    s->out[s->len + i] = c;
  }
  s->len += n;
}

// 32-bit limbs for 1074 bits and one more, the groups of nine digits of an
// integer below 2^1024 (35), and the digits of a double: one place for a carry,
// at most 315 in front of the point (35 groups) or 16 (an integer part below
// 2^53) with at most 1080 behind it (120 groups of nine for 1074 digits)
#define FM_LIMBS 36
#define FM_GROUPS 36
#define FM_NDIG 1104
#define FM_E9 1000000000u

// The decimal digits of a double: d[1 .. ni] in front of the point, d[ni + 1 ..
// end - 1] behind it, each 0 to 9. d[0] is the place of a carry of the
// rounding (lead is 0 if it is used, else 1). first is the index of the first
// digit that is not 0 (1 for the number 0, with zero set). sticky says that the
// double has digits behind d[end - 1] that are not all 0.
typedef struct {
  unsigned char d[FM_NDIG];
  int32_t ni;
  int32_t end;
  int32_t first;
  int32_t lead;
  int32_t sticky;
  int32_t zero;
} FmDec;

// Nine digits of g (below 10^9) behind the digits that are there
FM_OWN static void fm_group(FmDec *x, uint32_t g) {
  for (int32_t i = 8; i >= 0; i--) {
    x->d[x->end + i] = (unsigned char)(g % 10u);
    g /= 10u;
  }
  if (x->zero) {
    for (int32_t i = 0; i < 9; i++) {
      if (x->d[x->end + i]) {
        x->first = x->end + i;
        x->zero = 0;
        break;
      }
    }
  }
  x->end += 9;
}

// The digits of m * 2^e2 (m below 2^53, e2 from -1074 to 971): all those in
// front of the point, and behind it as many as the conversion needs to round:
// with `fixed` prec + 1 digits behind the point, else prec + 2 digits from the
// first one that is not 0. More only where a group of nine brings them, fewer
// where the number ends before.
FM_OWN static void fm_digits(FmDec *x, uint64_t m, int32_t e2, int32_t fixed,
                             int64_t prec) {
  uint32_t w[FM_LIMBS];
  x->lead = 1;
  x->sticky = 0;
  x->zero = 1;
  x->first = 1;
  if (e2 >= 0) {
    // an integer: m << e2, in at most 971 / 32 + 3 = 33 limbs
    int32_t word = e2 >> 5, bit = e2 & 31, n = word + 3;
    for (int32_t i = 0; i < n; i++) {
      w[i] = 0;
    }
    w[word] = (uint32_t)(m << bit);
    w[word + 1] = (uint32_t)((m << bit) >> 32);
    w[word + 2] = bit ? (uint32_t)(m >> (64 - bit)) : 0;
    while (n > 0 && w[n - 1] == 0) {
      n--;
    }
    // Its groups of nine digits, the lowest first: each pass divides the
    // integer by 10^9 and takes the remainder, until nothing is left. An
    // integer below 2^1024 has 309 digits: 35 groups.
    uint32_t g[FM_GROUPS];
    int32_t ng = 0;
    while (n > 0) {
      uint64_t rem = 0;
      for (int32_t i = n - 1; i >= 0; i--) {
        uint64_t cur = (rem << 32) | w[i];
        w[i] = (uint32_t)(cur / FM_E9);
        rem = cur % FM_E9;
      }
      g[ng++] = (uint32_t)rem;
      while (n > 0 && w[n - 1] == 0) {
        n--;
      }
    }
    x->end = 1;
    for (int32_t i = ng - 1; i >= 0; i--) {
      fm_group(x, g[i]);
    }
    if (ng == 0) {
      x->d[1] = 0;
      x->end = 2;
    } else {
      // without the zeros in front of the first group: the top group is not 0
      int32_t skip = x->first - 1;
      for (int32_t i = 1; i + skip < x->end; i++) {
        x->d[i] = x->d[i + skip];
      }
      x->end -= skip;
      x->first = 1;
    }
    x->ni = x->end - 1;
    return;
  }
  const int32_t k = -e2;
  uint64_t ip = k < 64 ? m >> k : 0;
  uint64_t fr = k < 64 ? m & ((1ull << k) - 1) : m;
  // the integer part, below 2^53: at most 16 digits
  unsigned char t[20];
  int32_t nt = 0;
  do {
    t[nt++] = (unsigned char)(ip % 10u);
    ip /= 10u;
  } while (ip);
  for (int32_t i = 0; i < nt; i++) {
    x->d[1 + i] = t[nt - 1 - i];
  }
  x->ni = nt;
  x->end = nt + 1;
  if (nt > 1 || x->d[1] != 0) {
    x->zero = 0;
  }
  // the fraction: fr / 2^k, in nl limbs of which the top one has r bits
  const int32_t nl = (k + 31) >> 5, r = k - 32 * (nl - 1);
  for (int32_t i = 0; i < nl; i++) {
    w[i] = 0;
  }
  w[0] = (uint32_t)fr;
  if (nl > 1) {
    w[1] = (uint32_t)(fr >> 32);
  }
  // Each pass multiplies the fraction by 10^9: what comes above its k bits
  // are the next nine digits, and the fraction that is left has nine digits
  // less. It is 0 after at most 120 passes (k <= 1074 digits), so d[] is
  // never written beyond 1 + 16 + 1080; the limbs below lo are 0 and stay 0.
  int32_t lo = 0;
  for (;;) {
    while (lo < nl && w[lo] == 0) {
      lo++;
    }
    if (lo == nl) {
      // the number ends here
      return;
    }
    if (fixed ? x->end - 1 - x->ni >= prec + 1
              : !x->zero && x->end - x->first >= prec + 2) {
      x->sticky = 1;
      return;
    }
    uint64_t carry = 0;
    for (int32_t i = lo; i < nl; i++) {
      uint64_t p = (uint64_t)w[i] * FM_E9 + carry;
      w[i] = (uint32_t)p;
      carry = p >> 32;
    }
    uint32_t g;
    if (r == 32) {
      g = (uint32_t)carry;
    } else {
      g = (w[nl - 1] >> r) | ((uint32_t)carry << (32 - r));
      w[nl - 1] &= (1u << r) - 1;
    }
    fm_group(x, g);
  }
}

// Rounds to the digits in front of d[cut], to nearest and a tie to the even
// digit. cut is at least 2; nothing is done if the digits end before it.
FM_OWN static void fm_round(FmDec *x, int64_t cut) {
  if (cut >= x->end) {
    return;
  }
  int32_t c = (int32_t)cut;
  int32_t r = x->d[c];
  // whether anything that is not 0 stands behind d[c]
  int32_t rest = x->sticky;
  for (int32_t i = c + 1; i < x->end && !rest; i++) {
    rest = x->d[i] != 0;
  }
  int32_t up = r > 5 || (r == 5 && (rest || (x->d[c - 1] & 1)));
  x->end = c;
  x->sticky = 0;
  if (!up) {
    return;
  }
  // one more in the last place: the nines in front of it become 0, and the
  // carry ends in the first digit that is no 9, or in d[0]
  int32_t i = c - 1;
  while (i >= 1 && x->d[i] == 9) {
    x->d[i] = 0;
    i--;
  }
  if (i == 0) {
    x->d[0] = 1;
    x->lead = 0;
  } else {
    x->d[i]++;
  }
  if (x->zero || i < x->first) {
    x->first = i;
    x->zero = 0;
  }
}

// The digit at index i: 0 behind the digits that are there
FM_OWN static char fm_digit(const FmDec *x, int64_t i) {
  return (char)('0' + (i < x->end ? x->d[i] : 0));
}

// n digits from index `from` on: those that are there, then zeros, which are
// counted and not stored
FM_OWN static void fm_run(FmSink *s, const FmDec *x, int64_t from, int64_t n) {
  int64_t have = x->end - from;
  if (have < 0) {
    have = 0;
  }
  if (have > n) {
    have = n;
  }
  for (int64_t i = 0; i < have; i++) {
    fm_put(s, (char)('0' + x->d[from + i]));
  }
  fm_fill(s, '0', (uint64_t)(n - have));
}

// One real conversion: conv is e, E, f, F, g or G; prec is negative if there is
// none; width is not negative.
FM_OWN static void fm_real(FmSink *s, double val, char conv, uint32_t flags,
                           int64_t width, int64_t prec) {
  union {
    double val;
    uint64_t bits;
  } u;
  u.val = val;
  const int32_t neg = (int32_t)(u.bits >> 63);
  const int32_t be = (int32_t)((u.bits >> 52) & 0x7FF);
  const uint64_t frac = u.bits & ((1ull << 52) - 1);
  const int32_t upper = conv == 'E' || conv == 'F' || conv == 'G';
  const char sign =
      neg ? '-' : (flags & FM_PLUS) ? '+' : (flags & FM_SPACE) ? ' ' : 0;
  const uint64_t ns = sign != 0;
  const uint64_t wd = (uint64_t)width;

  if (be == 0x7FF) {
    // inf and nan: never filled with zeros
    const char *t = frac ? (upper ? "NAN" : "nan") : (upper ? "INF" : "inf");
    uint64_t pad = wd > ns + 3 ? wd - ns - 3 : 0;
    if (!(flags & FM_LEFT)) {
      fm_fill(s, ' ', pad);
    }
    if (sign) {
      fm_put(s, sign);
    }
    fm_put(s, t[0]);
    fm_put(s, t[1]);
    fm_put(s, t[2]);
    if (flags & FM_LEFT) {
      fm_fill(s, ' ', pad);
    }
    return;
  }

  FmDec x;
  const uint64_t m = be ? frac | (1ull << 52) : frac;
  const int32_t e2 = be ? be - 1075 : -1074;
  // whether the text has an exponent, and the digits behind its point
  int32_t style_e;
  int64_t p;
  if (conv == 'f' || conv == 'F') {
    p = prec < 0 ? 6 : prec;
    fm_digits(&x, m, e2, 1, p);
    fm_round(&x, (int64_t)x.ni + 1 + p);
    style_e = 0;
  } else if (conv == 'e' || conv == 'E') {
    p = prec < 0 ? 6 : prec;
    fm_digits(&x, m, e2, 0, p);
    fm_round(&x, (int64_t)x.first + 1 + p);
    style_e = 1;
  } else {
    // g: P significant digits, as e if the exponent X is below -4 or not below
    // P, else as f; without # the zeros at the end go, and the point with them.
    // A value that the rounding takes up to 10^P has X = P and is written as e
    // with its P - 1 zeros, as 10^P itself is: 999999.5 is "1.00000e+06" with
    // "%#g" (glibc 2.43 writes "1.e+06" there).
    int64_t P = prec < 0 ? 6 : prec == 0 ? 1 : prec;
    fm_digits(&x, m, e2, 0, P - 1);
    fm_round(&x, (int64_t)x.first + P);
    int64_t X = (int64_t)x.ni - x.first;
    style_e = X < -4 || X >= P;
    p = style_e ? P - 1 : P - 1 - X;
    if (!(flags & FM_ALT)) {
      // the last digit that is not 0 among the p digits behind the point
      int64_t from = style_e ? (int64_t)x.first + 1 : (int64_t)x.ni + 1;
      int64_t last = from + p - 1;
      if (last > x.end - 1) {
        last = x.end - 1;
      }
      while (last >= from && x.d[last] == 0) {
        last--;
      }
      p = last >= from ? last - from + 1 : 0;
    }
  }
  const uint64_t point = p > 0 || (flags & FM_ALT);
  // the characters behind the sign
  uint64_t body;
  int64_t X = 0;
  uint64_t xd = 2;
  if (style_e) {
    X = (int64_t)x.ni - x.first;
    uint64_t ax = (uint64_t)(X < 0 ? -X : X);
    xd = ax >= 100 ? 3 : 2;
    body = 1 + point + (uint64_t)p + 2 + xd;
  } else {
    body = (uint64_t)(x.ni + 1 - x.lead) + point + (uint64_t)p;
  }
  uint64_t pad = wd > ns + body ? wd - ns - body : 0;
  if (!(flags & (FM_LEFT | FM_ZERO))) {
    fm_fill(s, ' ', pad);
  }
  if (sign) {
    fm_put(s, sign);
  }
  if ((flags & FM_ZERO) && !(flags & FM_LEFT)) {
    fm_fill(s, '0', pad);
  }
  if (style_e) {
    fm_put(s, fm_digit(&x, x.first));
    if (point) {
      fm_put(s, '.');
    }
    fm_run(s, &x, (int64_t)x.first + 1, p);
    fm_put(s, upper ? 'E' : 'e');
    fm_put(s, X < 0 ? '-' : '+');
    uint32_t ax = (uint32_t)(X < 0 ? -X : X);
    if (xd == 3) {
      fm_put(s, (char)('0' + ax / 100u));
    }
    fm_put(s, (char)('0' + ax / 10u % 10u));
    fm_put(s, (char)('0' + ax % 10u));
  } else {
    fm_run(s, &x, x.lead, (int64_t)x.ni + 1 - x.lead);
    if (point) {
      fm_put(s, '.');
    }
    fm_run(s, &x, (int64_t)x.ni + 1, p);
  }
  if (flags & FM_LEFT) {
    fm_fill(s, ' ', pad);
  }
}

// %d, %x, %X and %o of a 32-bit integer as C prints them
FM_OWN static void fm_int(FmSink *s, int32_t val, char conv, uint32_t flags,
                          int64_t width, int64_t prec) {
  // the digits, the lowest first: at most 11 (octal)
  char t[12];
  int32_t n = 0;
  uint32_t v = (uint32_t)val;
  char sign = 0;
  if (conv == 'd') {
    if (val < 0) {
      sign = '-';
      v = 0u - v;
    } else if (flags & FM_PLUS) {
      sign = '+';
    } else if (flags & FM_SPACE) {
      sign = ' ';
    }
  }
  const uint32_t base = conv == 'd' ? 10u : conv == 'o' ? 8u : 16u;
  const char ten = conv == 'X' ? 'A' : 'a';
  const uint32_t v0 = v;
  while (v) {
    uint32_t digit = v % base;
    t[n++] = (char)(digit < 10u ? (uint32_t)'0' + digit
                                : (uint32_t)ten + (digit - 10u));
    v /= base;
  }
  // the digits: at least prec of them, one without a precision; none for 0
  // with the precision 0
  uint64_t nd = (uint64_t)n;
  if (prec < 0) {
    if (nd == 0) {
      nd = 1;
    }
  } else if ((uint64_t)prec > nd) {
    nd = (uint64_t)prec;
  }
  // what stands in front of the digits: a sign, or "0x" with #
  uint64_t pre = sign != 0;
  if (flags & FM_ALT) {
    if (base == 16u && v0 != 0) {
      pre = 2;
    } else if (base == 8u && nd <= (uint64_t)n) {
      nd = (uint64_t)n + 1;
    }
  }
  uint64_t wd = (uint64_t)width;
  uint64_t pad = wd > pre + nd ? wd - pre - nd : 0;
  const int32_t zeros = (flags & FM_ZERO) && !(flags & FM_LEFT) && prec < 0;
  if (!(flags & FM_LEFT) && !zeros) {
    fm_fill(s, ' ', pad);
  }
  if (sign) {
    fm_put(s, sign);
  }
  if (pre == 2) {
    fm_put(s, '0');
    fm_put(s, conv);
  }
  if (zeros) {
    fm_fill(s, '0', pad);
  }
  fm_fill(s, '0', nd - (uint64_t)n);
  while (n > 0) {
    fm_put(s, t[--n]);
  }
  if (flags & FM_LEFT) {
    fm_fill(s, ' ', pad);
  }
}

// %s and %c: the n characters at t
FM_OWN static void fm_chars(FmSink *s, const char *t, uint64_t n,
                            uint32_t flags, int64_t width) {
  uint64_t wd = (uint64_t)width;
  uint64_t pad = wd > n ? wd - n : 0;
  if (!(flags & FM_LEFT)) {
    fm_fill(s, ' ', pad);
  }
  for (uint64_t i = 0; i < n; i++) {
    fm_put(s, t[i]);
  }
  if (flags & FM_LEFT) {
    fm_fill(s, ' ', pad);
  }
}

// What snprintf(out, size, fmt, ...) gives under the C locale: the text, cut
// to size - 1 characters and ended with a NUL if size is not 0, and the number
// of characters of the whole text; -1 if that is above the largest int or if
// the format has something that the compiler does not make.
FM_OWN int fmt_text(char *out, size_t size, const char *fmt, ...) {
  __builtin_va_list ap;
  __builtin_va_start(ap, fmt);
  FmSink s;
  s.out = out;
  s.cap = size ? size - 1 : 0;
  s.len = 0;
  int bad = 0;
  const char *f = fmt;
  while (*f) {
    if (*f != '%') {
      fm_put(&s, *f++);
      continue;
    }
    f++;
    uint32_t flags = 0;
    for (;; f++) {
      if (*f == '-') {
        flags |= FM_LEFT;
      } else if (*f == '+') {
        flags |= FM_PLUS;
      } else if (*f == ' ') {
        flags |= FM_SPACE;
      } else if (*f == '#') {
        flags |= FM_ALT;
      } else if (*f == '0') {
        flags |= FM_ZERO;
      } else {
        break;
      }
    }
    // a width and a precision of the format are numbers of at most four
    // digits; those of a * are any int: a negative width is the flag - and its
    // magnitude, a negative precision is none
    int64_t width = 0, prec = -1;
    if (*f == '*') {
      width = __builtin_va_arg(ap, int);
      if (width < 0) {
        flags |= FM_LEFT;
        width = -width;
      }
      f++;
    } else {
      for (; *f >= '0' && *f <= '9'; f++) {
        if (width <= 0x7FFFFFFF) {
          width = width * 10 + (*f - '0');
        }
      }
    }
    if (*f == '.') {
      f++;
      if (*f == '*') {
        prec = __builtin_va_arg(ap, int);
        if (prec < 0) {
          prec = -1;
        }
        f++;
      } else {
        prec = 0;
        for (; *f >= '0' && *f <= '9'; f++) {
          if (prec <= 0x7FFFFFFF) {
            prec = prec * 10 + (*f - '0');
          }
        }
      }
    }
    const char c = *f;
    if (c == 0) {
      bad = 1;
      break;
    }
    f++;
    if (c == '%') {
      fm_put(&s, '%');
    } else if (c == 'e' || c == 'E' || c == 'f' || c == 'F' || c == 'g' ||
               c == 'G') {
      fm_real(&s, __builtin_va_arg(ap, double), c, flags, width, prec);
    } else if (c == 'd' || c == 'x' || c == 'X' || c == 'o') {
      fm_int(&s, __builtin_va_arg(ap, int), c, flags, width, prec);
    } else if (c == 'c') {
      char ch = (char)(unsigned char)__builtin_va_arg(ap, int);
      fm_chars(&s, &ch, 1, flags, width);
    } else if (c == 's') {
      const char *t = __builtin_va_arg(ap, const char *);
      if (t == NULL) {
        // as glibc: the word if it has room in the precision
        t = prec < 0 || prec >= 6 ? "(null)" : "";
      }
      // its characters, at most as many as the precision
      uint64_t n = 0;
      while ((prec < 0 || n < (uint64_t)prec) && t[n]) {
        n++;
      }
      fm_chars(&s, t, n, flags, width);
    } else {
      bad = 1;
      break;
    }
  }
  __builtin_va_end(ap);
  if (size) {
    out[s.len < s.cap ? s.len : s.cap] = 0;
  }
  return bad || s.len > 0x7FFFFFFFull ? -1 : (int)s.len;
}

// The text of "%.*g" with `digits` significant digits for x, in the `size`
// bytes at buf, which are enough for it and its NUL; returns its length
FM_OWN static size_t fm_general(char *buf, size_t size, int digits, double x) {
  FmSink s;
  s.out = buf;
  s.cap = size - 1;
  s.len = 0;
  fm_real(&s, x, 'g', 0, 0, digits);
  size_t len = s.len < s.cap ? (size_t)s.len : s.cap;
  buf[len] = 0;
  return len;
}

// `$sscanf(str, format, destinations)` (Verilog-AMS 2023, 9.5.4.2). The compiler
// has checked the format, a string literal: its conversions are `%%`, `%d`,
// `%f`, `%e`, `%g`, `%r`, `%s` and `%m`, each but `%%` with an optional `*` and
// an optional maximum field width of at least 1. A call of the module is one
// call of sscanf_count, for its value, and one call for each destination that
// the value says was assigned (sscanf_int, sscanf_real, sscanf_str): each scans
// the string by the format again, up to its conversion. They read their
// operands and write nothing but a text of the table of texts above; the
// conversions that assign are counted from 0.
//
// A number is read here and not by the C library, whose functions read by the
// locale of the process (under a locale with a decimal comma strtod reads "1.5"
// as 1): the same text is the same number on every target and in every thread.

// A decimal number as the nearest double, half to even, by integer arithmetic
// alone: a natural number of SC_LIMBS limbs of 32 bits, the lowest first. 800
// digits are more than the exact middle of two doubles has; what stands behind
// them only says whether the number is above that middle.
#define SC_LIMBS 132
#define SC_DIGITS 800
typedef struct {
  uint32_t w[SC_LIMBS];
  int32_t n;
} ScBig;

static void sc_muladd(ScBig *b, uint32_t m, uint32_t a) {
  uint64_t c = a;
  for (int32_t i = 0; i < b->n; i++) {
    c += (uint64_t)b->w[i] * m;
    b->w[i] = (uint32_t)c;
    c >>= 32;
  }
  if (c && b->n < SC_LIMBS) {
    b->w[b->n++] = (uint32_t)c;
  }
}

// the number of bits of v
static int32_t sc_len(uint64_t v) {
  int32_t len = 0;
  while (v) {
    len++;
    v >>= 1;
  }
  return len;
}

static int64_t sc_bits(const ScBig *b) {
  return b->n ? 32 * (int64_t)(b->n - 1) + sc_len(b->w[b->n - 1]) : 0;
}

static uint32_t sc_bit(const ScBig *b, int64_t i) {
  return i < 32 * (int64_t)b->n ? (b->w[i >> 5] >> (i & 31)) & 1 : 0;
}

static int32_t sc_cmp(const ScBig *a, const ScBig *b) {
  if (a->n != b->n) {
    return a->n < b->n ? -1 : 1;
  }
  for (int32_t i = a->n - 1; i >= 0; i--) {
    if (a->w[i] != b->w[i]) {
      return a->w[i] < b->w[i] ? -1 : 1;
    }
  }
  return 0;
}

// a -= b, where a >= b
static void sc_sub(ScBig *a, const ScBig *b) {
  uint64_t borrow = 0;
  for (int32_t i = 0; i < a->n; i++) {
    uint64_t d = (uint64_t)a->w[i] - (i < b->n ? b->w[i] : 0) - borrow;
    a->w[i] = (uint32_t)d;
    borrow = (d >> 32) & 1;
  }
  while (a->n && !a->w[a->n - 1]) {
    a->n--;
  }
}

// a = 2 a + in
static void sc_shl1(ScBig *a, uint32_t in) {
  uint32_t c = in;
  for (int32_t i = 0; i < a->n; i++) {
    uint32_t t = a->w[i] >> 31;
    a->w[i] = (a->w[i] << 1) | c;
    c = t;
  }
  if (c && a->n < SC_LIMBS) {
    a->w[a->n++] = c;
  }
}

// The double nearest to (q + f) * 2^exp2 with 0 <= f < 1, where f is not 0 if
// and only if sticky; q is not 0 and has at least 54 bits unless f is 0.
static double sc_round(uint64_t q, int64_t exp2, int sticky, int neg) {
  const uint64_t inf = 0x7FFull << 52;
  int32_t len = sc_len(q);
  int64_t e = len - 1 + exp2;
  uint64_t bits;
  if (e > 1023) {
    bits = inf;
  } else {
    // the bits that the double has: 53, or fewer below the smallest normal one
    int32_t nb = e < -1022 ? (int32_t)(e + 1075) : 53;
    uint64_t mant = 0;
    if (nb >= 0) {
      int32_t drop = len - nb;
      if (drop <= 0) {
        mant = q << -drop;
      } else {
        mant = drop >= 64 ? 0 : q >> drop;
        int half = (q >> (drop - 1)) & 1;
        int rest = sticky || (q & ((1ull << (drop - 1)) - 1)) != 0;
        if (half && (rest || (mant & 1))) {
          mant++;
        }
      }
    }
    if (nb == 53) {
      if (mant >> 53) {
        mant >>= 1;
        e++;
      }
      bits = e > 1023 ? inf
                      : ((uint64_t)(e + 1023) << 52) | (mant & ((1ull << 52) - 1));
    } else {
      // a subnormal number, or the smallest normal one
      bits = mant;
    }
  }
  if (neg) {
    bits |= 1ull << 63;
  }
  union {
    uint64_t bits;
    double val;
  } res;
  res.bits = bits;
  return res.val;
}

// The n characters at s are digits with at most one '.', and '_' (which is no
// part of the number); the value is that number times 10^exp10.
static double sc_decimal(const char *s, size_t n, int64_t exp10, int neg) {
  ScBig d;
  d.n = 0;
  d.w[0] = 0;
  int64_t nd = 0, e10 = exp10;
  int point = 0, trunc = 0;
  for (size_t i = 0; i < n; i++) {
    char c = s[i];
    if (c == '.') {
      point = 1;
      continue;
    }
    if (c < '0' || c > '9') {
      continue;
    }
    uint32_t v = (uint32_t)(c - '0');
    if (nd == 0 && v == 0) {
      // a zero in front of the first digit that counts
      e10 -= point;
      continue;
    }
    if (nd < SC_DIGITS) {
      if (d.n == 0) {
        d.w[0] = v;
        d.n = 1;
      } else {
        sc_muladd(&d, 10, v);
      }
      nd++;
      e10 -= point;
    } else {
      trunc |= v != 0;
      e10 += !point;
    }
  }
  if (nd == 0) {
    return neg ? -0.0 : 0.0;
  }
  // the value is in [10^(dexp-1), 10^dexp): beyond the doubles, or d / p or d
  // with a power of ten
  int64_t dexp = nd + e10;
  if (dexp > 310) {
    return sc_round(1, 2000, 0, neg);
  }
  if (dexp < -330) {
    return neg ? -0.0 : 0.0;
  }
  ScBig p;
  p.w[0] = 1;
  p.n = 1;
  for (int64_t k = e10; k > 0; k--) {
    sc_muladd(&d, 10, 0);
  }
  for (int64_t k = e10; k < 0; k++) {
    sc_muladd(&p, 10, 0);
  }
  // the first 58 bits of floor(d * 2^sh / p), by restoring division from the top
  int64_t sh = sc_bits(&p) + 59 - sc_bits(&d);
  if (sh < 0) {
    sh = 0;
  }
  ScBig r;
  r.n = 0;
  r.w[0] = 0;
  uint64_t q = 0;
  int64_t i = sc_bits(&d) + sh;
  while (i > 0 && !(q >> 57)) {
    i--;
    sc_shl1(&r, i >= sh ? sc_bit(&d, i - sh) : 0);
    uint64_t qb = 0;
    if (sc_cmp(&r, &p) >= 0) {
      sc_sub(&r, &p);
      qb = 1;
    }
    q = (q << 1) | qb;
  }
  int sticky = trunc || r.n != 0;
  for (int64_t j = i - sh - 1; j >= 0 && !sticky; j--) {
    sticky = sc_bit(&d, j) != 0;
  }
  return sc_round(q, i - sh, sticky, neg);
}

// White space, in the format and in the string: the six characters of C. (The
// standard names blanks, tabs, newlines and formfeeds; with these alone the
// carriage return of a line that ends as Windows ends it would be part of a
// %s.)
static int sc_space(char c) {
  return c == ' ' || c == '\t' || c == '\n' || c == '\f' || c == '\r' ||
         c == '\v';
}

static int sc_digit(char c) { return c >= '0' && c <= '9'; }

// %d: the number of characters of the field at s, at most max: a sign, a
// digit, then digits and '_'. 0 if there is no digit behind the sign. *digits
// is where the digits start. No character behind the end of the string is read:
// its end is none of the characters of a field.
static size_t sc_int_field(const char *s, size_t max, int *neg, size_t *digits) {
  size_t i = 0;
  *neg = 0;
  if (i < max && (s[i] == '+' || s[i] == '-')) {
    *neg = s[i] == '-';
    i++;
  }
  *digits = i;
  if (!(i < max && sc_digit(s[i]))) {
    return 0;
  }
  while (i < max && (sc_digit(s[i]) || s[i] == '_')) {
    i++;
  }
  return i;
}

// %f, %e, %g, and %r if scale: the field at s, at most max characters: a sign,
// digits with at most one point, then an exponent, or for %r one scale factor
// directly behind the digits. The digits are s[*m0 .. *m1), *exp10 is their
// power of ten. 0 if that is no number: no digit, or an exponent letter without
// a digit behind it (as much of the string as can begin a number is the field,
// and the field is no number).
static size_t sc_real_field(const char *s, size_t max, int scale, int *neg,
                            size_t *m0, size_t *m1, int64_t *exp10) {
  size_t i = 0, nd = 0;
  *neg = 0;
  *exp10 = 0;
  if (i < max && (s[i] == '+' || s[i] == '-')) {
    *neg = s[i] == '-';
    i++;
  }
  *m0 = i;
  for (; i < max && sc_digit(s[i]); i++) {
    nd++;
  }
  if (i < max && s[i] == '.') {
    size_t j = i + 1, fd = 0;
    for (; j < max && sc_digit(s[j]); j++) {
      fd++;
    }
    // "1." and ".5", not "."
    if (nd + fd > 0) {
      i = j;
      nd += fd;
    }
  }
  *m1 = i;
  if (nd == 0) {
    return 0;
  }
  if (i < max && (s[i] == 'e' || s[i] == 'E')) {
    size_t j = i + 1;
    int eneg = 0;
    if (j < max && (s[j] == '+' || s[j] == '-')) {
      eneg = s[j] == '-';
      j++;
    }
    if (!(j < max && sc_digit(s[j]))) {
      return 0;
    }
    int64_t e = 0;
    for (; j < max && sc_digit(s[j]); j++) {
      // more than any string has digits: such a number is 0 or infinite
      if (e < ((int64_t)1 << 40)) {
        e = e * 10 + (s[j] - '0');
      }
    }
    *exp10 = eneg ? -e : e;
    // an exponent: no scale factor behind it
    return j;
  }
  if (scale && i < max) {
    const char *factors = "TGMKkmunpfa";
    const int32_t power[] = {12, 9, 6, 3, 3, -3, -6, -9, -12, -15, -18};
    for (int32_t k = 0; factors[k]; k++) {
      if (s[i] == factors[k]) {
        *exp10 = power[k];
        return i + 1;
      }
    }
  }
  return i;
}

// what a call wants of its conversion
#define SC_COUNT 0
#define SC_INT 1
#define SC_REAL 2
#define SC_STR 3

// What the conversion `want` took
typedef struct {
  // whether it assigned
  int found;
  // SC_STR: its field
  const char *at;
  size_t len;
  // SC_INT: the low 32 bits of the number of a %d, the sign applied first
  int32_t ival;
  // SC_REAL: the number of any numeric conversion
  double rval;
} ScItem;

// Scans src by fmt and returns the value of $sscanf: the number of conversions
// that assigned, or -1 where the string ended before the first conversion was
// completed (one that assigns, one with `*`, or %m; a character of the format
// and %% are none). *item is what the conversion number `want` took, counted
// from 0 among those that assign; `kind` says which of its values is computed.
// The scan stops behind that conversion.
static int32_t sc_scan(const char *src, const char *fmt, int32_t want, int kind,
                       ScItem *item) {
  const char *s = src ? src : "";
  const char *f = fmt;
  int32_t count = 0, convs = 0;
  item->found = 0;
  while (*f) {
    // white space in the format: any white space of the string, also none
    if (sc_space(*f)) {
      while (sc_space(*f)) {
        f++;
      }
      while (sc_space(*s)) {
        s++;
      }
      continue;
    }
    // any other character is itself
    if (*f != '%') {
      if (*s == 0) {
        goto input;
      }
      if (*s != *f) {
        return count;
      }
      s++;
      f++;
      continue;
    }
    f++;
    int suppress = 0;
    if (*f == '*') {
      suppress = 1;
      f++;
    }
    // the maximum field width: the compiler has made sure that it is in
    // 1..2147483647
    size_t max = (size_t)-1;
    if (sc_digit(*f)) {
      uint64_t width = 0;
      for (; sc_digit(*f); f++) {
        if (width <= UINT32_MAX) {
          width = width * 10 + (uint64_t)(*f - '0');
        }
      }
      if (width < max) {
        max = (size_t)width;
      }
    }
    char c = *f++;
    // %m reads nothing, skips nothing and cannot fail: the compiler makes the
    // text
    if (c == 'm') {
      if (!suppress) {
        if (count == want) {
          item->found = 1;
          return count + 1;
        }
        count++;
      }
      convs++;
      continue;
    }
    while (sc_space(*s)) {
      s++;
    }
    if (*s == 0) {
      goto input;
    }
    if (c == '%') {
      if (*s != '%') {
        return count;
      }
      s++;
      continue;
    }
    size_t n = 0, m0 = 0, m1 = 0;
    int neg = 0;
    int64_t exp10 = 0;
    if (c == 'd') {
      n = sc_int_field(s, max, &neg, &m0);
      m1 = n;
    } else if (c == 's') {
      while (n < max && s[n] != 0 && !sc_space(s[n])) {
        n++;
      }
    } else {
      n = sc_real_field(s, max, c == 'r', &neg, &m0, &m1, &exp10);
    }
    // a matching failure
    if (n == 0) {
      return count;
    }
    if (!suppress) {
      if (count == want) {
        item->found = 1;
        item->at = s;
        item->len = n;
        if (kind == SC_INT && c == 'd') {
          uint32_t v = 0;
          for (size_t i = m0; i < n; i++) {
            if (sc_digit(s[i])) {
              v = v * 10u + (uint32_t)(s[i] - '0');
            }
          }
          item->ival = (int32_t)(neg ? 0u - v : v);
        }
        if (kind == SC_REAL && c != 's') {
          item->rval = sc_decimal(s + m0, m1 - m0, exp10, neg);
        }
        return count + 1;
      }
      count++;
    }
    convs++;
    s += n;
  }
  return count;
input:
  return convs == 0 ? -1 : count;
}

// The value of $sscanf(text, format, ...)
int32_t sscanf_count(const char *text, const char *format) {
  ScItem item;
  return sc_scan(text, format, -1, SC_COUNT, &item);
}

// What the conversion k, a %d, gives an integer destination; 0 if it did not
// assign (the module asks only for one that did)
int32_t sscanf_int(const char *text, const char *format, int32_t k) {
  ScItem item;
  item.ival = 0;
  sc_scan(text, format, k, SC_INT, &item);
  return item.found ? item.ival : 0;
}

// What the conversion k, a numeric one, gives a real destination (a real
// conversion into an integer destination is this number, cast as an assignment
// casts it)
double sscanf_real(const char *text, const char *format, int32_t k) {
  ScItem item;
  item.rval = 0.0;
  sc_scan(text, format, k, SC_REAL, &item);
  return item.found ? item.rval : 0.0;
}

// What the conversion k, a %s, gives its destination: a text of the table of
// texts. The empty string if it did not assign, and without memory.
const char *sscanf_str(const char *text, const char *format, int32_t k) {
  ScItem item;
  item.at = "";
  item.len = 0;
  sc_scan(text, format, k, SC_STR, &item);
  if (!item.found) {
    return "";
  }
  // a text has at most INT32_MAX characters (str_alloc)
  int32_t len = item.len < INT32_MAX ? (int32_t)item.len : INT32_MAX - 1;
  char *res = str_alloc(len);
  if (res == NULL) {
    return "";
  }
  memcpy(res, item.at, (size_t)len);
  res[len] = '\0';
  return str_intern(res, len);
}

// A number of a table file or a noise-table file (tm_parse): the n characters
// at s, which have no white space among them, are a sign, digits with a point
// among them or without one, and an exponent, or less of that. Returns 0 if
// they are no such number, and for more than TM_NUM_LEN - 1 characters.
//
// The scanner reads it, as a %g of $sscanf, and not the C library, whose
// strtod reads by the locale of the process: the point is a point in every
// process, and the value is the double nearest to the text. The characters are
// a number if the field of the %g is all of them: what stands behind a number
// ("1.5m", "1,5", "0x10"), "inf", "nan" and a NUL character leave a shorter
// field or none.
//
// The characters are copied by a loop that stays a loop (FM_OWN) and is no
// call of memcpy: a library with a table needs no function of the C library
// for its numbers that it did not need before.
FM_OWN static int tm_number(const char *s, size_t n, double *val) {
  char buf[TM_NUM_LEN];
  if (n == 0 || n >= TM_NUM_LEN) {
    return 0;
  }
  for (size_t i = 0; i < n; i++) {
    buf[i] = s[i];
  }
  buf[n] = 0;
  ScItem item;
  item.len = 0;
  item.rval = 0.0;
  sc_scan(buf, "%g", 0, SC_REAL, &item);
  if (!item.found || item.len != n) {
    return 0;
  }
  *val = item.rval;
  return 1;
}

// The text is made and read here, as a real of a display task and a number of
// a table file are, and not by snprintf and strtod of the C library: the
// message has a point under every locale. TM_SHOW_LEN is more than the 24
// characters of the longest text of 17 digits. An infinity is no number of a
// table file: its text is that of 17 digits, "inf", as that of 6.
static void tm_show(char *buf, double x) {
  for (int digits = 6; digits <= 17; digits++) {
    size_t len = fm_general(buf, TM_SHOW_LEN, digits, x);
    double back;
    if (tm_number(buf, len, &back) && back == x) {
      break;
    }
  }
}
