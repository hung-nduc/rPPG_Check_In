---
title: Deck brief (detailed)
description: Tell deck new how you want the talk set up. Nothing is scored.
mode: survey
id: deck-brief-detailed
---

Questions marked Required have no safe default. Skip any other question and it takes the default shown. When you press Finish, the answers go back to the terminal that opened this page; you can close the tab afterwards.

# The talk

## Theme {id=theme}

Required. How the deck looks. Pick the style that matches the audience.

- [ ] HUST - Course work and formal talks, in the university's colours
- [ ] Personal formal - Introducing yourself to colleagues: light, one accent, plain sans
- [ ] Personal - Presenting yourself as a person: dark, more colour, larger type, room for photos

## Aspect ratio {id=aspect}

The shape of the slides. If the room is unknown, choose 16:9. Default if skipped: 16:9.

- [ ] 16:9 - TVs and most modern projectors
- [ ] 4:3 - Older projectors

## Length in minutes {type=short id=minutes}

The planned length of the talk, Q&A included when you plan a Q&A slide. Default if skipped: 10.

## Output formats {type=multi id=formats}

What to build. Several are fine; PPTX and PDF are the usual pair. Default if skipped: pptx, pdf.

- [ ] PPTX - Formal decks and editing in PowerPoint
- [ ] HTML - Quick talks and light interaction
- [ ] PDF - Printing and sending
- [ ] Presenterm - Personal or code-heavy talks in a terminal; images and shapes are limited

## Language {id=language}

The language of the slide labels (Agenda, References, Thank you). Default if skipped: en.

- [ ] English - Labels in English
- [ ] Tiếng Việt - Labels in Vietnamese

# The content

## Title or topic {type=short id=title}

The title of the talk, or just its topic. Leave it empty to decide later. Optional.

## What should Claude do? What to stress, what to avoid {type=essay id=request}

In your own words. Claude reads this first and will not ask the brief questions again. Optional.

## What should the audience remember? {type=short id=message}

The one message to leave behind, in a sentence. Optional.

## What is the talk built from? {type=multi id=kinds}

Tick everything that applies. Nothing yet is only for when you have no sources. 'Nothing yet, just the topic' cannot be combined with the others. Optional.

- [ ] A paper or papers I'm presenting - Put the PDFs or a .bib in content/
- [ ] My own results: data or measurements - Put the CSV, Excel or other data files in content/
- [ ] Figures that are already made - Put the images in content/
- [ ] My notes, or a report or thesis draft - Put the files in content/
- [ ] The lecturer's slides, assignment or rubric - Put the files in content/; its sections are followed
- [ ] Nothing yet, just the topic - Claude outlines from the topic, then asks you for sources
- [ ] Something else - Say what it is {input="What is it?"}

## Material that is not in content/ yet, or lives elsewhere {type=short id=elsewhere}

Where to find it, for example a link, a Zotero collection or a folder path. Optional.

## Presentation date or deadline {type=short id=date}

Free text, for example 12 Dec 2026. Optional.

# More detail (skip what you don't know)

## Occasion {id=occasion}

Required. What the talk is for. It decides the story structure.

- [ ] Course presentation - Problem, method, result, so-what
- [ ] Lab meeting - Progress, problems, next steps
- [ ] Journal club - Paper walk-through in IMRaD order
- [ ] Thesis defence - Question, method, results, contribution, limits
- [ ] Conference - One clear message, strict timing
- [ ] Self-introduction - Who you are, what you did, what you want

## Audience {type=short id=audience}

Who will listen, and what they already know. One line is enough. Optional.

## Q&A time in minutes {type=short id=qa_minutes}

Time for questions after the talk. 0 if none. Default if skipped: 0.

## Room {id=room}

Whose computer shows the slides. Default if skipped: unknown.

- [ ] My own laptop - Fonts and PPTX features are safe
- [ ] A lab or room PC - Fonts may be missing: embed fonts or send PDF
- [ ] Not sure - Plan for a PDF backup

## Required sections or the lecturer's rubric {type=essay id=required_sections}

Required. Section titles the lecturer expects, separated by commas. Type none if there are none.

## Group members {type=short id=group_members}

Names separated by commas, or none for a solo talk. Optional.

## Speaker notes {id=speaker_notes}

Draft notes under each slide (marked as drafts). Default if skipped: yes.

- [ ] Yes - Notes are drafted and printed with deck notes
- [ ] No - Slides only

## Handout {id=handout}

A printable handout for the audience. Default if skipped: no.

- [ ] Yes - Plan a handout
- [ ] No - No handout

## Slide kinds {type=multi id=slides}

Each ticked kind becomes a placeholder slide with a TODO title, in a sensible order, with planned minutes. Default if skipped: opening, agenda, background, method, results, conclusion, references, thank-you.

- [ ] Opening / title - The title slide
- [ ] Agenda - What the talk covers
- [ ] Background - What the audience needs to know first
- [ ] Problem - What is missing or broken
- [ ] Method - What you did
- [ ] Results - What you found
- [ ] Discussion - What it means, and its limits
- [ ] Conclusion / takeaways - Two or three messages to keep
- [ ] Q&A - A closing slide for questions
- [ ] Thank you - The closing slide
- [ ] References - Generated from the citations
- [ ] Backup - A spare slide after the end for likely questions
