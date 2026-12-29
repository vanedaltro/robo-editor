# Software of others in Solder

Solder itself has the [MIT license](LICENSE). It simulates schematics with
[Ohmic](https://github.com/CyberdyneCorp/ohmic), which is part of every download and of the browser
demo. Ohmic may be used under the MIT license:

```text
MIT License

Copyright (c) 2026 The Ohmic contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

Its models BSIM and HICUM were developed by universities. Their notices follow, as Ohmic has them.
"This crate" is the part of Ohmic with the model. The fonts have their own licenses:
[JetBrains Mono](crates/app/assets/JetBrainsMono-LICENSE.txt) and
[IBM Plex Sans](crates/app/assets/IBMPlexSans-LICENSE.txt).

### Origin and terms of the BSIM models

The models BSIM1 to BSIM4 and BSIMSOI were developed by the **BSIM Research Group of the University of
California, Berkeley**. This crate acknowledges that work, as its terms ask.

The equations in this crate are derived from Berkeley's C code, in the copy that ngspice 47
distributes. **They were changed**: rewritten in Rust, divided into functions, with derivatives by
dual numbers in place of the written ones, and with several versions in one place. Berkeley and the
ngspice team have not checked the result, and errors in it are not theirs. No other code of ngspice
is used.

| Version | Copyright notice of the original | Terms |
| --- | --- | --- |
| BSIM1 | Copyright 1990 Regents of the University of California. All rights reserved. Author: 1985 Hong J. Park, Thomas L. Quarles | Terms of SPICE3 (`BSD-3-Clause.txt` below) |
| BSIM2 | Copyright 1990 Regents of the University of California. All rights reserved. Author: 1985 Hong J. Park, Thomas L. Quarles; 1988 Min-Chie Jeng, Hong J. Park, Thomas L. Quarles | Terms of SPICE3 (`BSD-3-Clause.txt` below) |
| BSIM4 4.8.3 | Copyright (c) 2025 University of California. Project Directors: Prof. Sayeef Salahuddin and Prof. Chenming Hu. [Developers](https://www.bsim.berkeley.edu/models/bsim4/auth_bsim4/) | Educational Community License 2.0 (`ECL-2.0.txt` below) |
| BSIM4 4.7.0 and 4.6.5 | Copyright 2006 Regents of the University of California. All rights reserved. Weidong Liu, Xuemei Xi, Mohan Dunga, Wenwei Yang, Tanvir Morshed, Darsen Lu, Ali Niknejad, Chenming Hu | Terms of BSIM4 (`B4TERMS_OF_USE` below) |
| BSIM4 4.5.0 | Copyright 2005 Regents of the University of California. All rights reserved. Weidong Liu, Xuemei Xi, Mohan Dunga, Ali Niknejad, Chenming Hu | Terms of BSIM4 4.5 (`B4TERMS_OF_USE.4.5` below) |
| BSIM3 3.3.0 | Copyright 2004 Regents of the University of California. All rights reserved. Min-Chie Jeng, Jianhui Huang, Mansun Chan, Gary W. Ng, Weidong Liu, Xuemei Xi | Terms of BSIM3 (`B3TERMS_OF_USE` below) |
| BSIM3 3.2.4 | Copyright 2001 Regents of the University of California. All rights reserved. The same authors | Terms of BSIM3 (`B3TERMS_OF_USE` below) |
| BSIM3 3.1 | Copyright 1990 Regents of the University of California. All rights reserved. Author: 1995 Min-Chie Jeng and Mansun Chan. Modified by Mansun Chan (1995) and Paolo Nenzi 2002; BSIM3v3.1, released by yuhua 96/12/08 | Terms of SPICE3 (`BSD-3-Clause.txt` below) |
| BSIM3 3.0 | Copyright 1990 Regents of the University of California. All rights reserved. Author: 1991 JianHui Huang and Min-Chie Jeng; 1995 Min-Chie Jeng and Mansun Chan. Modified by Mansun Chan (1995) | Terms of SPICE3 (`BSD-3-Clause.txt` below) |
| BSIMSOI 4.4 | Copyright 2010 Regents of the University of California. All rights reserved. Samuel Fung, Dennis Sinitsky, Stephen Tang, Pin Su, Hui Wan, Wei Jin, Xuemei Xi, Wenwei Yang, Chung-Hsun Lin, Ali Niknejad, Chenming Hu; released by Tanvir Morshed on 12/16/2010 | Terms of BSIMSOI (`BSIMSOI_TERMS_OF_USE` below) |
| BSIM3SOI PD 2.2.3 | Copyright 1990 Regents of the University of California. All rights reserved. Author: 1998 Samuel Fung, Dennis Sinitsky and Stephen Tang. Modified by Pin Su, Weidong Liu, Jan Feng, Wei Jin and Hui Wan | Terms of BSIMSOI (`BSIMSOI_TERMS_OF_USE` below) |
| BSIMDD 2.1 and BSIMFD 2.1 | Copyright 1999 Regents of the University of California. All rights reserved. Author: Weidong Liu and Pin Su Feb 1999; 1998 Samuel Fung, Dennis Sinitsky and Stephen Tang. Modified by Pin Su and Wei Jin 99/9/27 | Terms of BSIMSOI (`BSIMSOI_TERMS_OF_USE` below) |

BSIM1 and BSIM2 are part of SPICE3, and the files of BSIM3 3.0 and 3.1 come without terms of their own.
The terms of the whole program hold for them, as the file `COPYING` of ngspice has them.

The files of BSIMSOI 4.4 name Darsen Lu, Tanvir Morshed, Larry Wagner, Calvin Bittner and Geoffrey Coram as authors of
later changes as well.

Weidong Liu and Xuemei Xi also changed the files of others, and Chenming Hu directed the BSIM4 project. The
copies of ngspice name Paolo Nenzi, Dietmar Warning and Holger Vogt as authors of later changes to some of them.

The files of BSIM4 4.8.3 carry this notice:

> Licensed under Educational Community License, Version 2.0 (the "License"); you may not use this file except in
> compliance with the License. You may obtain a copy of the license at <http://opensource.org/licenses/ECL-2.0>
> Unless required by applicable law or agreed to in writing, software distributed under the License is distributed on
> an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied. See the License for the
> specific language governing permissions and limitations under the License.
>
> BSIM4 model is supported by the members of Silicon Integration Initiative's Compact Model Coalition. A link to the
> most recent version of this standard can be found at: <http://www.si2.org/cmc>

That statement is about the original. The Compact Model Coalition has no part in this crate.

The terms of Berkeley allow use, change and redistribution. They forbid charging for the code of the
University itself, ask that these notices stay with every copy, and exclude all warranties. Who
distributes Ohmic with this crate has to keep this file and the folder `LICENSES`.

Each file that is derived from Berkeley's code names the original file and version in its first
lines. All other files of this crate are under the licence of Ohmic, MIT or Apache-2.0.

### Origin and terms of the HICUM model

HICUM Level 2 was developed by **Michael Schroter** and his team at TU Dresden and the University of
California, San Diego. This crate acknowledges that work, as its terms ask.

The equations are in `model/hicum_l2.va`. That file is derived from the public Verilog-A code of
version 2.34, [hicumL2V2p34.va](https://www.iee.et.tu-dresden.de/iee/eb/forsch/Hicum_PD/HicumQ/hicumL2V2p34.va),
of the [HICUM group](https://www.iee.et.tu-dresden.de/iee/eb/hic_new/hic_intro.html). **It was
changed**, and its first lines say how. The step from 2.34 to 2.4.0 follows the published release
notes and manual of version 2.4.0; the authors' own file of that version was not used. No code of
ngspice or any other simulator is in it. The authors have not checked the result, and errors in it
are not theirs.

With the physical constants of the authors, the model gives the results that they published for
version 2.4.0 in all digits that a solver finds: see `crates/ohmic-session/tests/hicum.rs`.

The notice and terms of the original:

> COPYRIGHT NOTICE (Originator: Michael Schroter)
>
> The terms under which the HICUM/L2 software is provided are as follows:
> The Software is distributed as is, completely without expressed
> or implied warranty or service support. Michael Schroter and his team
> members are not liable for the condition or performance of the software.
> Michael Schroter owns the copyright and grants users a perpetual,
> irrevocable, worldwide, non-exclusive, royalty-free license with respect
> to the software as set forth below.
> Michael Schroter hereby disclaims all implied warranties.
> Michael Schroter grants the users the right to modify, copy, and
> redistribute the software and documentation, both within the user's
> organization and externally, subject to the following restrictions.
> 1. The users agree not to charge for the model owner code itself but may
> charge for additions, extensions, or support.
> 2. In any product based on the software, the users agree to acknowledge
> Michael Schroter that developed the model and software. This
> acknowledgment shall appear in the product documentation.
> 3. Users agree to obey all government restrictions governing
> redistribution or export of the software.
> 4. The Users agree to reproduce any copyright notice which appears on
> the software and documentation on any copy or modification of such
> made available to others.

Who distributes Ohmic with this crate has to keep this file and the notice in the model file. All
other files of this crate are under the licence of Ohmic, MIT or Apache-2.0.

## Terms of the BSIM models

### B3TERMS_OF_USE

````text
The terms under which the software is provided  are as the following.

Software is distributed as is, completely without warranty or service
support. The University of California and its employees are not liable
for the condition or performance of the software.

The University owns the copyright but shall not be liable for any
infringement of copyright or other proprietary rights brought by third
parties against the users of the software.

The University of California hereby disclaims all implied warranties.

The University of California grants the users the right to modify, copy,
and redistribute the software and documentation, both within the user's
organization and externally, subject to the following restrictions:

1. The users agree not to charge for the University of California code
   itself but may charge for additions, extensions, or support.

2. In any product based on the software, the users agree to acknowledge
   the UC Berkeley BSIM Research Group that developed the software. This
   acknowledgment shall appear in the product documentation.

3. The users agree to obey all U.S. Government restrictions governing
   redistribution or export of the software.

4. The users agree to reproduce any copyright notice which appears on
   the software on any copy or modification of such made available 
   to others.
````

### B4TERMS_OF_USE

````text
The terms under which the software is provided  are as the following.

Software is distributed as is, completely without warranty or service
support. The University of California and its employees are not liable
for the condition or performance of the software.

The University owns the copyright but shall not be liable for any
infringement of copyright or other proprietary rights brought by third
parties against the users of the software.

The University of California hereby disclaims all implied warranties.

The University of California grants the users the right to modify, copy,
and redistribute the software and documentation, both within the user's
organization and externally, subject to the following restrictions:

1. The users agree not to charge for the University of California code
   itself but may charge for additions, extensions, or support.

2. In any product based on the software, the users agree to acknowledge
   the UC Berkeley BSIM Research Group that developed the software. This
   acknowledgment shall appear in the product documentation.

3. The users agree to obey all U.S. Government restrictions governing
   redistribution or export of the software.

4. The users agree to reproduce any copyright notice which appears on
   the software on any copy or modification of such made available
   to others.

Chenming Hu, and Weidong Liu
Mar. 2000
````

### B4TERMS_OF_USE.4.5

````text
The terms under which the software is provided  are as the following.

Software is distributed as is, completely without warranty or service
support. The University of California and its employees are not liable
for the condition or performance of the software.

The University owns the copyright but shall not be liable for any
infringement of copyright or other proprietary rights brought by third
parties against the users of the software.

The University of California hereby disclaims all implied warranties.

The University of California grants the users the right to modify, copy,
and redistribute the software and documentation, both within the user's
organization and externally, subject to the following restrictions:

1. The users agree not to charge for the University of California code
   itself but may charge for additions, extensions, or support.

2. In any product based on the software, the users agree to acknowledge
   the UC Berkeley BSIM Research Group that developed the software. This
   acknowledgment shall appear in the product documentation.

3. The users agree to obey all U.S. Government restrictions governing
   redistribution or export of the software.

4. The users agree to reproduce any copyright notice which appears on
   the software on any copy or modification of such made available
   to others.

Chenming Hu, and Jane Xuemei Xi 
April. 2003
````

### BSD-3-Clause.txt

````text
Copyright 1985 - 2018, Regents of the University of California and others

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice,
this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
this list of conditions and the following disclaimer in the documentation
and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
contributors may be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.
````

### BSIMSOI_TERMS_OF_USE

````text
The terms under which the software is provided  are as the following.

Software is distributed as is, completely without warranty or service
support. The University of California and its employees are not liable
for the condition or performance of the software.

The University owns the copyright but shall not be liable for any
infringement of copyright or other proprietary rights brought by third
parties against the users of the software.

The University of California hereby disclaims all implied warranties.

The University of California grants the users the right to modify, copy,
and redistribute the software and documentation, both within the user's
organization and externally, subject to the following restrictions

1. The users agree not to charge for the University of California code
itself but may charge for additions, extensions, or support.

2. In any product based on the software, the users agree to acknowledge
the UC Berkeley BSIM Research Group that developed the software. This
acknowledgment shall appear in the product documentation.

3. The users agree to obey all U.S. Government restrictions governing
redistribution or export of the software.

4. The users agree to reproduce any copyright notice which appears on
the software on any copy or modification of such made available 
to others.
````

### ECL-2.0.txt

````text
Educational Community License
Version 2.0, April 2007

http://www.osedu.org/licenses/

The Educational Community License version 2.0 ("ECL") consists of the Apache 2.0 license, modified to change the scope of the patent grant in section 3 to be specific to the needs of the education communities using this license. The original Apache 2.0 license can be found at: http://www.apache.org/licenses/LICENSE-2.0

TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

1. Definitions.

"License" shall mean the terms and conditions for use, reproduction, and distribution as defined by Sections 1 through 9 of this document.

"Licensor" shall mean the copyright owner or entity authorized by the copyright owner that is granting the License.

"Legal Entity" shall mean the union of the acting entity and all other entities that control, are controlled by, or are under common control with that entity. For the purposes of this definition, "control" means (i) the power, direct or indirect, to cause the direction or management of such entity, whether by contract or otherwise, or (ii) ownership of fifty percent (50%) or more of the outstanding shares, or (iii) beneficial ownership of such entity.

"You" (or "Your") shall mean an individual or Legal Entity exercising permissions granted by this License.

"Source" form shall mean the preferred form for making modifications, including but not limited to software source code, documentation source, and configuration files.

"Object" form shall mean any form resulting from mechanical transformation or translation of a Source form, including but not limited to compiled object code, generated documentation, and conversions to other media types.

"Work" shall mean the work of authorship, whether in Source or Object form, made available under the License, as indicated by a copyright notice that is included in or attached to the work (an example is provided in the Appendix below).

"Derivative Works" shall mean any work, whether in Source or Object form, that is based on (or derived from) the Work and for which the editorial revisions, annotations, elaborations, or other modifications represent, as a whole, an original work of authorship. For the purposes of this License, Derivative Works shall not include works that remain separable from, or merely link (or bind by name) to the interfaces of, the Work and Derivative Works thereof.

"Contribution" shall mean any work of authorship, including the original version of the Work and any modifications or additions to that Work or Derivative Works thereof, that is intentionally submitted to Licensor for inclusion in the Work by the copyright owner or by an individual or Legal Entity authorized to submit on behalf of the copyright owner. For the purposes of this definition, "submitted" means any form of electronic, verbal, or written communication sent to the Licensor or its representatives, including but not limited to communication on electronic mailing lists, source code control systems, and issue tracking systems that are managed by, or on behalf of, the Licensor for the purpose of discussing and improving the Work, but excluding communication that is conspicuously marked or otherwise designated in writing by the copyright owner as "Not a Contribution."

"Contributor" shall mean Licensor and any individual or Legal Entity on behalf of whom a Contribution has been received by Licensor and subsequently incorporated within the Work.

2. Grant of Copyright License.

Subject to the terms and conditions of this License, each Contributor hereby grants to You a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable copyright license to reproduce, prepare Derivative Works of, publicly display, publicly perform, sublicense, and distribute the Work and such Derivative Works in Source or Object form.

3. Grant of Patent License.

Subject to the terms and conditions of this License, each Contributor hereby grants to You a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable (except as stated in this section) patent license to make, have made, use, offer to sell, sell, import, and otherwise transfer the Work, where such license applies only to those patent claims licensable by such Contributor that are necessarily infringed by their Contribution(s) alone or by combination of their Contribution(s) with the Work to which such Contribution(s) was submitted. If You institute patent litigation against any entity (including a cross-claim or counterclaim in a lawsuit) alleging that the Work or a Contribution incorporated within the Work constitutes direct or contributory patent infringement, then any patent licenses granted to You under this License for that Work shall terminate as of the date such litigation is filed. Any patent license granted hereby with respect to contributions by an individual employed by an institution or organization is limited to patent claims where the individual that is the author of the Work is also the inventor of the patent claims licensed, and where the organization or institution has the right to grant such license under applicable grant and research funding agreements. No other express or implied licenses are granted.

4. Redistribution.

You may reproduce and distribute copies of the Work or Derivative Works thereof in any medium, with or without modifications, and in Source or Object form, provided that You meet the following conditions:

     a. You must give any other recipients of the Work or Derivative Works a copy of this License; and

     b. You must cause any modified files to carry prominent notices stating that You changed the files; and

     c. You must retain, in the Source form of any Derivative Works that You distribute, all copyright, patent, trademark, and attribution notices from the Source form of the Work, excluding those notices that do not pertain to any part of the Derivative Works; and

     d. If the Work includes a "NOTICE" text file as part of its distribution, then any Derivative Works that You distribute must include a readable copy of the attribution notices contained within such NOTICE file, excluding those notices that do not pertain to any part of the Derivative Works, in at least one of the following places: within a NOTICE text file distributed as part of the Derivative Works; within the Source form or documentation, if provided along with the Derivative Works; or, within a display generated by the Derivative Works, if and wherever such third-party notices normally appear. The contents of the NOTICE file are for informational purposes only and do not modify the License. You may add Your own attribution notices within Derivative Works that You distribute, alongside or as an addendum to the NOTICE text from the Work, provided that such additional attribution notices cannot be construed as modifying the License.

You may add Your own copyright statement to Your modifications and may provide additional or different license terms and conditions for use, reproduction, or distribution of Your modifications, or for any such Derivative Works as a whole, provided Your use, reproduction, and distribution of the Work otherwise complies with the conditions stated in this License.

5. Submission of Contributions.

Unless You explicitly state otherwise, any Contribution intentionally submitted for inclusion in the Work by You to the Licensor shall be under the terms and conditions of this License, without any additional terms or conditions. Notwithstanding the above, nothing herein shall supersede or modify the terms of any separate license agreement you may have executed with Licensor regarding such Contributions.

6. Trademarks.

This License does not grant permission to use the trade names, trademarks, service marks, or product names of the Licensor, except as required for reasonable and customary use in describing the origin of the Work and reproducing the content of the NOTICE file.

7. Disclaimer of Warranty.

Unless required by applicable law or agreed to in writing, Licensor provides the Work (and each Contributor provides its Contributions) on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied, including, without limitation, any warranties or conditions of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A PARTICULAR PURPOSE. You are solely responsible for determining the appropriateness of using or redistributing the Work and assume any risks associated with Your exercise of permissions under this License.

8. Limitation of Liability.

In no event and under no legal theory, whether in tort (including negligence), contract, or otherwise, unless required by applicable law (such as deliberate and grossly negligent acts) or agreed to in writing, shall any Contributor be liable to You for damages, including any direct, indirect, special, incidental, or consequential damages of any character arising as a result of this License or out of the use or inability to use the Work (including but not limited to damages for loss of goodwill, work stoppage, computer failure or malfunction, or any and all other commercial damages or losses), even if such Contributor has been advised of the possibility of such damages.

9. Accepting Warranty or Additional Liability.

While redistributing the Work or Derivative Works thereof, You may choose to offer, and charge a fee for, acceptance of support, warranty, indemnity, or other liability obligations and/or rights consistent with this License. However, in accepting such obligations, You may act only on Your own behalf and on Your sole responsibility, not on behalf of any other Contributor, and only if You agree to indemnify, defend, and hold each Contributor harmless for any liability incurred by, or claims asserted against, such Contributor by reason of your accepting any such warranty or additional liability.

END OF TERMS AND CONDITIONS

APPENDIX: How to apply the Educational Community License to your work

To apply the Educational Community License to your work, attach
the following boilerplate notice, with the fields enclosed by
brackets "[]" replaced with your own identifying information.
(Don't include the brackets!) The text should be enclosed in the
appropriate comment syntax for the file format. We also recommend
that a file or class name and description of purpose be included on
the same "printed page" as the copyright notice for easier
identification within third-party archives.

  Copyright [yyyy] [name of copyright owner] Licensed under the
  Educational Community License, Version 2.0 (the "License"); you may
  not use this file except in compliance with the License. You may
  obtain a copy of the License at

  http://www.osedu.org/licenses/ECL-2.0

  Unless required by applicable law or agreed to in writing,
  software distributed under the License is distributed on an "AS IS"
  BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express
  or implied. See the License for the specific language governing
  permissions and limitations under the License.
````
