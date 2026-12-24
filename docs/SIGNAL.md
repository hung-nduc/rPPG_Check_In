# Signal chain, version 1 (DRAFT)

The exact steps from colour averages to a heart rate. The Python reference
(`analysis/rppg_ref/chain.py`) is the definition; the Rust hub (`hub/src/signal.rs`) must give
the same heart rate within 0.5 bpm on every 15 s window of a recorded session (Gate 2). Every
choice below is made so that both sides can follow it exactly: no adaptive smoothing, fixed
filter coefficients, and no tracking between windows unless it is switched on (optional steps
below).

Regions and the skin mask are in [PROTOCOL.md](PROTOCOL.md) sections 6 and 7.

## Constants

| Name | Value | Meaning |
| --- | --- | --- |
| `FS` | 30 Hz | Resampling rate |
| `BAND` | 0.7–4.0 Hz | Heart rate band, 42–240 bpm |
| `MAX_GAP` | 0.5 s | Longer gaps are not bridged |
| `POS_LEN` | 48 samples (1.6 s) | POS window |
| `CHROM_LEN` | 48 samples, step 24 | CHROM Hann windows |
| `WIN` | 15 s (450 samples) | Samples per heart rate estimate; one estimate per second |
| `SEG` | 10 s (300 samples), step 1 s (30 samples) | Welch segments inside a window |
| `NFFT` | 4096 | FFT length (zero padding), bin = 30/4096 Hz = 0.44 bpm |
| `HALF_SHARE` | 0.3 | Half-frequency check threshold |
| `SNR_HALF_WIDTH` | 0.1 Hz | Signal bins around f0 and 2 f0 |
| Quality | good ≥ 3 dB, fair ≥ 0 dB, weak below | Label from SNR |

## Steps

1. **Colour traces.** For every frame with a face: mean R, G, B per region (L1 and L2 from the
   decoded JPEG, L3 from the payload) at time `t0_hub` (capture time on the hub clock, ns). A
   region with count 0 is missing in that frame.
2. **Resample** each region's R, G, B onto the grid `t_k = t_start + k / FS` by linear
   interpolation between the two neighbouring samples. A grid point whose neighbours are more
   than `MAX_GAP` apart, or that lies outside the samples, is missing (NaN).
3. **Pulse per region** on each run of consecutive non-missing grid points:
   - POS: for each start `s` with `s + POS_LEN` inside the run, `C = X[s:s+POS_LEN] / mean`
     (per channel), `S1 = G − B`, `S2 = G + B − 2R`,
     `h = S1 + (std(S1) / std(S2)) · S2`, then add `h − mean(h)` into the pulse at
     `s:s+POS_LEN`. std is the population standard deviation (ddof 0); a zero std counts as
     1e-12.
   - CHROM: windows of `CHROM_LEN` stepped by 24, `C` as above, `X = 3R − 2G`,
     `Y = 1.5R + G − 1.5B`, `S = X − (std(X) / std(Y)) · Y`, add
     `hann(CHROM_LEN) · (S − mean(S))`. (Band-passing X and Y inside each window, as in de Haan
     and Jeanne 2013, is left out: the whole trace is band-passed in step 4.)
   - Pulse samples outside any run stay missing.
4. **Band-pass** each run's pulse with the 4th-order Butterworth filter below, forward only,
   zero initial state, as two biquads (direct form II transposed, as `scipy.signal.sosfilt`):

   ```text
   b0, b1, b2, a0, a1, a2
   0.07909371811698926, 0.15818743623397852, 0.07909371811698926, 1.0, -1.0578730338698499, 0.45331893326639167
   1.0, -2.0, 1.0, 1.0, -1.8104676460327398, 0.8352161615670907
   ```

   These are `scipy.signal.butter(2, [0.7, 4.0], btype="bandpass", fs=30, output="sos")`.
5. **Windows.** One estimate each second: window end `t_end` on the grid, every 30th grid point
   from the first point where 15 s of grid exist. The window is the last 450 samples. A region
   is used in a window only if none of its 450 samples is missing; with no usable region the
   window has no heart rate.
6. **Spectra.** For a pulse window `p` (450 samples): divide by its std. Welch: Hann-windowed
   segments of 300 samples starting at 0, 30, …, 150 (6 segments), each minus its own mean,
   `|rfft(segment · hann, NFFT)|²`, averaged with equal weights. Full-window periodogram for
   SNR: `|rfft((p − mean) · hann(450), NFFT)|²`. `hann(n)` is the symmetric Hann window of
   numpy (`np.hanning`).
7. **Fusion of regions.** Sum the usable regions' Welch spectra; the coarse peak `fc` is the
   strongest bin inside `BAND`. Each region's weight is `10^(SNR_r(fc) / 10)` (SNR from its
   periodogram, step 9), normalised to sum 1. The fused pulse is `Σ w_r · p_r` (each `p_r`
   already divided by its std).
8. **Heart rate.** Welch spectrum of the fused pulse; `f0` = strongest bin inside `BAND`.
   Half-frequency check: the bin `h` nearest `f0 / 2`; if `h` is inside `BAND`, its power is at
   least `HALF_SHARE` times the peak's, and it is a local maximum (≥ both neighbours), then
   `f0 = freq[h]`. Heart rate = `60 · f0`.
9. **SNR** (de Haan and Jeanne 2013) from the periodogram of the fused pulse: signal = bins
   within ±0.1 Hz of `f0` or of `2 f0`, noise = all other bins, both counted only inside
   `BAND`; `SNR = 10 · log10(signal / noise)`.
10. **Output per window:** `t_end` (ms, hub clock), bpm, SNR, quality label, the regions used
    and their weights.

## Optional steps

Both are off by default; with both off the output is that of steps 1 to 10. `--track` and
`--agree` in the Python reference and the `replay` binary, `track` and `agree` in
`rppg/ctrl/config` for the hub.

**Tracking** (`TRACK_SIGMA` = 2 bpm, `TRACK_FLOOR` = 1e-6) keeps a posterior over the bins
inside `BAND` from one window to the next. For each window with a heart rate:

- likelihood `L` = Welch power of the fused pulse in those bins, divided by its sum; if step 8
  moved to the half frequency, the bins within 0.1 Hz of the original peak are zeroed first;
- transition `T[i,j] = exp(-0.5 ((b_i - b_j) / TRACK_SIGMA)^2) + TRACK_FLOOR`, `b` = bin in bpm,
  each column `j` divided by its sum;
- posterior = `L` for the first window, else `(T · posterior) * L`, divided by its sum (if that
  is zero or not finite, the state is dropped and the window stays untracked);
- heart rate = the strongest bin of the posterior (the first on a tie); SNR as in step 9 at
  that bin. Regions and weights do not change.

A window without a heart rate, and a new session, drop the state.

**Agreement check** (`AGREE` = 8 bpm), on the final heart rate (tracked if tracking is on). It
passes when the other method (CHROM for POS and the reverse, untracked, same window) is within
`AGREE` of it, and at least two usable regions (all, if fewer) have their own heart rate
(step 8) within `AGREE` of it. If it fails the quality is `weak`; heart rate and SNR stay.

## Finger reference

From `ref_ppg.csv` (infrared channel, 100 Hz): the samples are put on their own time axis,
resampled to an even 100 Hz, band-passed 0.7–4 Hz (4th-order Butterworth, forward and backward
offline), inverted (more blood, less light), and beats found with
`scipy.signal.find_peaks(distance = 0.33 s, prominence = 0.3 · std)`. The reference heart rate of
a window is `60 / median(beat intervals)` over the beats inside the same 15 s window as the
camera estimate; fewer than 5 beats in a window means no reference for it. A step of more than
0.1 s between two samples is a gap: no beat is taken inside it, no beat interval across it is
counted, and a window with less than 12 of its 15 s of data has no reference. The hub's live
value (`hub/src/finger/hr.rs`) is the same rule, filtering only the last 15 s.
