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
extern double log(double);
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

char *simparam_str(void *params_, void *handle, uint32_t *flags, char *name) {
  OsdiSimParas *params = params_;
  // the names of the string parameters end with a null pointer, like those of
  // the real ones, and have their values at the same places in vals_str
  for (int i = 0; params->vals_str && params->names_str[i]; i++) {
    char *p1, *p2;
    int eq;
    SCMP(p1, p2, params->names_str[i], name, eq);
    if (eq) {
      return params->vals_str[i];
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
int fmt_char_idx(double val) {
  int exp = ((int)log(val)) / 3;
  int pos = exp + NUM_FMT;

  if (pos < 0) {
    return 0;
  }
  if (pos >= NUM_FMT) {
    return NUM_FMT - 1;
  }
  return pos;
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

// $table_model with the samples in arrays (Verilog-AMS 2023, 9.21)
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
//                samples, and what their computation needs besides
//   then         what the look-up needs besides, see tm_layout()
//
// What a look-up has is not the value alone. Around the inputs the interpolant
// is a polynomial of each input: of the degree 0 for the closest point, 1 for
// linear interpolation and 3 for a cubic spline, and of a lower one beyond the
// samples. The look-up has its Taylor coefficients at the inputs, P = the
// product of (degree + 1) over the inputs, the innermost input counting
// fastest. The module evaluates that polynomial at the inputs, where it is the
// first coefficient, and so has the derivatives of the function, of every
// order, by the rules that it has for a polynomial.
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
#define TM_CUBIC 3
// what holds beyond an end
#define TM_CONSTANT 0
#define TM_BEYOND_LINEAR 1
#define TM_ERROR 2

#define TM_INTERP(c) ((c) & 15u)
#define TM_LOW(c) (((c) >> 4) & 15u)
#define TM_HIGH(c) (((c) >> 8) & 15u)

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
  // the input of an error, its value there and the samples it is held against
  uint32_t err_dim;
  double err_x, err_lo, err_hi;
} TmTable;

#define TM_ROW(t, i) ((t)->rows + (size_t)(i) * (t)->width)

// The parts of the block `tab` for `n` samples. Returns the size of the block,
// which the compiler computes the same way (TableLayout in hir_ty).
static uint32_t tm_layout(TmTable *t, double *tab, uint32_t n, uint32_t ndim,
                          const uint32_t *ctrl) {
  t->ndim = ndim;
  t->width = ndim + 1;
  t->cap = n;
  t->ctrl = ctrl;
  t->stride[ndim] = 1;
  for (uint32_t k = ndim; k-- > 0;) {
    t->stride[k] = t->stride[k + 1] * (TM_INTERP(ctrl[k]) + 1);
  }
  uint32_t off = TM_HEAD + t->stride[0] + ndim;
  t->rows = tab + off;
  off += n * t->width;
  t->aux = tab + off;
  if (TM_INTERP(ctrl[ndim - 1]) == TM_CUBIC) {
    off += 2 * n;
  }
  t->ws = tab + off;
  for (uint32_t k = 0; k < ndim; k++) {
    uint32_t w;
    if (TM_INTERP(ctrl[k]) != TM_CUBIC) {
      // the two isolines around the input
      w = 2 * t->stride[k + 1];
    } else if (k + 1 == ndim) {
      // the spline of an isoline of samples is computed when they are captured
      w = 0;
    } else {
      // every isoline, their values of the input, and the spline through them
      w = n * (t->stride[k + 1] + 3);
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
  if (k + 1 == t->ndim && TM_INTERP(t->ctrl[k]) == TM_CUBIC) {
    tm_spline(TM_ROW(t, lo) + k, t->width, TM_ROW(t, lo) + t->ndim, t->width,
              hi - lo, TM_LOW(t->ctrl[k]), TM_HIGH(t->ctrl[k]), t->aux + lo,
              t->aux + t->cap + lo);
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

  if (interp == TM_CUBIC) {
    if (k + 1 == t->ndim) {
      tm_cubic_at(TM_ROW(t, lo) + k, t->width, TM_ROW(t, lo) + t->ndim,
                  t->width, hi - lo, t->aux + lo, xk, out, 1);
      return 0;
    }
    // "Cubic spline interpolation generates a spline for each isoline being
    // interpolated.": the spline through what every isoline has at the inner
    // inputs, one for each of the coefficients
    double *lines = ws;
    double *ts = ws + (size_t)t->cap * S;
    double *M = ts + t->cap;
    double *cc = M + t->cap;
    uint32_t m = 0;
    for (uint32_t p = lo, q; p < hi; p = q, m++) {
      q = tm_upper(t, k, p, hi, TM_ROW(t, p)[k]);
      ts[m] = TM_ROW(t, p)[k];
      if (tm_node(t, k + 1, p, q, x, lines + (size_t)m * S, next)) {
        return 1;
      }
    }
    for (uint32_t i = 0; i < S; i++) {
      tm_spline(ts, 1, lines + i, S, m, TM_LOW(c), TM_HIGH(c), M, cc);
      tm_cubic_at(ts, 1, lines + i, S, m, M, xk, out + i, S);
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
    // no value: the coefficients of an earlier look-up are not of this one
    for (uint32_t i = 0; i < t.stride[0]; i++) {
      out[i] = 0.0;
    }
    char *msg = malloc(TM_MSG_LEN);
    if (msg != NULL) {
      snprintf(msg, TM_MSG_LEN, "$table_model, %s: %s\n", where, what);
    }
    tm_fatal(handle, flags, msg);
    return tok;
  }
  for (uint32_t k = 0; k < ndim; k++) {
    if (x[k] != x[k]) {
      // an input that is no number: neither is the value
      for (uint32_t i = 0; i < t.stride[0]; i++) {
        out[i] = x[k];
      }
      return tok;
    }
  }
  if (tm_node(&t, 0, 0, (uint32_t)tab[TM_COUNT], x, out, t.ws)) {
    for (uint32_t i = 0; i < t.stride[0]; i++) {
      out[i] = 0.0;
    }
    char *msg = malloc(TM_MSG_LEN);
    if (msg != NULL) {
      snprintf(msg, TM_MSG_LEN,
               "$table_model, %s: input %u is %g, beyond the samples %g to %g "
               "at an end that has E in the control string\n",
               where, t.err_dim + 1, t.err_x, t.err_lo, t.err_hi);
    }
    tm_fatal(handle, flags, msg);
  }
  return tok;
}

// A coefficient of the last look-up, or one of its inputs
double table_coeff(double *tab, uint32_t off, double tok) {
  (void)tok;
  return tab[off];
}
